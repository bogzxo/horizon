//! The type names a `.scene.hor` / `.prefab.hor` may use, and what they stand for.
//!
//! The C# engine finds types by scanning assemblies (`HidlTypeRegistry`). Rust has no reflection,
//! so a game (or [`Registry::standard`], for the engine's own 2D components) registers each type
//! with a [`ComponentType`]: a full name, a way to make one, and typed properties. The same
//! description reads a scene's `properties` into a component, writes a live component back out
//! (see [`SceneSpec::capture`](super::SceneSpec::capture)), lists what exists and edits one
//! property of a live component by name.

use std::{borrow::Cow, collections::HashMap, rc::Rc};

use glam::{Vec2, Vec3};
use horizon_core::Color;
use horizon_graphics::{Filter, Image};
use horizon_hidl::{Unit, Value};
use horizon_scene::{Component, ComponentId, EntityId, World};

use super::documents::{ComponentSpec, SpawnReport};
use super::layers::{self, LayerUse};
use super::props::{self, PropertyInfo, PropertyKind};
use super::scope::SceneAssets;
use crate::components2d::SpriteTexture;

pub(super) fn property_name_eq(a: &str, b: &str) -> bool {
    a.bytes().filter(|byte| *byte != b'_')
        .map(|byte| byte.to_ascii_lowercase())
        .eq(b.bytes().filter(|byte| *byte != b'_').map(|byte| byte.to_ascii_lowercase()))
}

/// Authored properties, in file order.
pub type Props = [(String, Value)];

/// Each component of an entity with its properties, `None` for one that no type is registered for.
#[derive(Default)]
pub(crate) struct Remembered(Vec<(ComponentId, Option<(usize, Vec<(String, Value)>)>)>);

/// Adds what a raw type name stands for to an entity: `(world, entity, authored properties)`.
pub type Factory = Box<dyn Fn(&mut World, EntityId, &Props) -> Result<(), String>>;

/// What a spawn needs besides the world: the scene's assets and the sprite textures made so far
/// (sprites of one image share one [`SpriteTexture`], so they batch).
pub struct SpawnContext<'a> {
    assets: Option<&'a SceneAssets>,
    entity_layer: i32,
    /// The project's, of the registry that is at work.
    layers: Option<Rc<[String]>>,
    textures: HashMap<String, SpriteTexture>,
}

impl<'a> SpawnContext<'a> {
    /// `assets` resolves `AssetPath` / `FontPath` properties; without it a component that names
    /// an asset reports a failure instead of loading one from the operating system.
    pub fn new(assets: Option<&'a SceneAssets>) -> Self {
        Self {
            assets,
            entity_layer: 0,
            layers: None,
            textures: HashMap::new(),
        }
    }

    pub fn assets(&self) -> Option<&SceneAssets> {
        self.assets
    }

    /// The `layer` of the entity being made: the starting sorting layer of its renderers.
    pub fn entity_layer(&self) -> i32 {
        self.entity_layer
    }

    pub(crate) fn set_entity_layer(&mut self, layer: i32) {
        self.entity_layer = layer;
    }

    /// The one texture for `key` (a content path and layer), made from `image` the first time.
    pub fn texture(&mut self, key: &str, image: &Image) -> SpriteTexture {
        self.textures
            .entry(key.to_owned())
            .or_insert_with(|| SpriteTexture::new(image.clone()))
            .clone()
    }

    pub(crate) fn require_assets(&self, what: &str) -> Result<&'a SceneAssets, String> {
        self.assets.ok_or_else(|| {
            format!("{what} requires the assets of the scene (SceneAssets::install)")
        })
    }
}

/// Which properties of a component are meant. One with a dot in its name is in a group, `fog.density` in `fog`, and documents
/// and scripts have an object for each group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// All of them, each with its whole name.
    Whole,
    /// Those that are in no group.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    Own,
    /// Those of one group, with their whole names.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    Group(&'static str),
}

impl Part {
    fn has(self, group: Option<&'static str>) -> bool {
        match self {
            Self::Whole => true,
            Self::Own => group.is_none(),
            Self::Group(name) => group == Some(name),
        }
    }

    /// Whether the property of this name is in it.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    pub(crate) fn names(self, property: &'static str) -> bool {
        self.has(group_of(property).map(|(group, _)| group))
    }

    /// Whether what belongs to the component as such is in it, its switch above all.
    fn has_switch(self) -> bool {
        !matches!(self, Self::Group(_))
    }
}

/// The group in the name of a property, and its name in there.
pub(crate) fn group_of(name: &str) -> Option<(&str, &str)> {
    name.split_once('.')
}

/// Properties by their whole names, as documents write them: an object for each group.
fn in_groups(flat: Vec<(String, Value)>) -> Vec<(String, Value)> {
    if !flat.iter().any(|(name, _)| group_of(name).is_some()) {
        return flat;
    }
    let mut out: Vec<(String, Value)> = Vec::with_capacity(flat.len());
    for (name, value) in flat {
        let Some((group, field)) = group_of(&name) else {
            out.push((name, value));
            continue;
        };
        let there = out.iter_mut().find_map(|(name, value)| match value {
            Value::Object(fields) if name == group => Some(fields),
            _ => None,
        });
        match there {
            Some(fields) => fields.push((field.to_owned(), value)),
            None => out.push((group.to_owned(), Value::Object(vec![(field.to_owned(), value)]))),
        }
    }
    out
}

struct Property<T> {
    info: PropertyInfo,
    group: Option<&'static str>,
    /// Set for a property that takes the names of layers.
    layers: Option<LayerUse>,
    get: Box<dyn Fn(&T) -> Value>,
    /// Whether `get` would give a value equal to this one, worked out without making it.
    same: Box<dyn Fn(&T, &Value) -> bool>,
    /// Writes what `get` gives over the numbers of an earlier value, for a vector. A moving body
    /// has a new velocity in every tick, and this one needs no new list for it.
    write: Option<Box<dyn Fn(&T, &mut [f32])>>,
    set: Box<dyn Fn(&mut T, &Value) -> Result<(), String>>,
}

impl<T> Property<T> {
    fn assign(&self, component: &mut T, value: &Value, layers: Option<&[String]>) -> Result<(), String> {
        match self.layers {
            Some(used) => (self.set)(component, &*layers::resolve(layers, used, value)?),
            None => (self.set)(component, value),
        }
    }
}

type Finish<T> = Box<dyn Fn(&mut T, &mut SpawnContext<'_>, &Props) -> Result<(), String>>;
type Attach =
    Box<dyn Fn(&mut World, EntityId, &mut SpawnContext<'_>, &Props) -> Result<(), String>>;
type Extra<T> = Box<dyn Fn(&World, EntityId, &T, &mut Vec<(String, Value)>)>;
type ExtraSame<T> = Box<dyn Fn(&World, EntityId, &T, &Props) -> bool>;

/// How one component type is made, read and written.
///
/// ```ignore
/// registry.register(
///     ComponentType::new("Game.Health", Health::default)
///         .category("Gameplay")
///         .float("Max", |h| h.max, |h, v| h.max = v)
///         .bool("Regenerates", |h| h.regen, |h, v| h.regen = v),
/// );
/// ```
pub struct ComponentType<T: Component> {
    full_name: String,
    category: String,
    make: Box<dyn Fn() -> T>,
    properties: Vec<Property<T>>,
    virtuals: Vec<PropertyInfo>,
    /// Other names a property goes by in a file, and the property.
    /// The property that is set before all others, wherever the file has it.
    leading: Option<&'static str>,
    finish: Option<Finish<T>>,
    attach: Option<Attach>,
    extra: Option<Extra<T>>,
    extra_same: Option<ExtraSame<T>>,
    /// See [`noted`](Self::noted).
    #[cfg(feature = "nanite")]
    said: Option<fn(&T) -> u64>,
}

fn too_small(above: impl std::fmt::Display) -> String {
    format!("the number must be greater than {above}. Omit the field or use null for the automatic value")
}

impl<T: Component> ComponentType<T> {
    fn apply_fields(
        &self,
        value: &mut T,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) -> Option<bool> {
        let mut enabled = None;
        let leads = |name: &str| {
            self.leading
                .is_some_and(|leading| property_name_eq(leading, name))
        };
        let first = authored.iter().filter(|(name, _)| leads(name));
        let rest = authored.iter().filter(|(name, _)| !leads(name));
        for (name, v) in first.chain(rest) {
            if name.eq_ignore_ascii_case("Enabled") && !self.knows(name) {
                match props::read_bool(v) {
                    Ok(on) => enabled = Some(on),
                    Err(error) => report.failures.push((
                        entity.to_owned(),
                        format!("{}.Enabled", self.full_name),
                        error,
                    )),
                }
                continue;
            }
            match self
                .properties
                .iter()
                .find(|p| property_name_eq(p.info.name, name))
            {
                Some(p) => {
                    if let Err(message) = p.assign(value, v, ctx.layers.as_deref()) {
                        report.failures.push((
                            entity.to_owned(),
                            format!("{}.{name}", self.full_name),
                            message,
                        ));
                    }
                }
                None if self.knows(name) => {}
                None if strict => report
                    .unknown_properties
                    .push(format!("{entity}: {}.{name}", self.full_name)),
                None => {}
            }
        }
        if let Some(finish) = &self.finish {
            if let Err(message) = finish(value, ctx, authored) {
                report
                    .failures
                    .push((entity.to_owned(), self.full_name.clone(), message));
            }
        }
        enabled
    }

    fn of(&self, part: Part) -> impl Iterator<Item = &Property<T>> {
        self.properties.iter().filter(move |property| part.has(property.group))
    }

    fn count(&self, part: Part) -> usize {
        if part == Part::Whole { self.properties.len() } else { self.of(part).count() }
    }

    fn values(&self, component: &T, part: Part) -> impl Iterator<Item = (String, Value)> {
        self.of(part).map(|property| (property.info.name.to_owned(), (property.get)(component)))
    }

    /// Whether [`values`](Self::values) would give `last` again.
    fn same(&self, component: &T, part: Part, last: &Props) -> bool {
        self.of(part).zip(last).all(|(property, (_, value))| (property.same)(component, value))
    }

    /// Brings `last`, which [`values`](Self::values) gave earlier, up to date.
    fn renew(&self, component: &T, part: Part, last: &mut Props, changed: &mut dyn FnMut(&str, &Value)) {
        for (property, (name, value)) in self.of(part).zip(last) {
            if !(property.same)(component, value) {
                match (&property.write, &mut *value) {
                    (Some(write), Value::Vector(numbers)) => write(component, numbers),
                    _ => *value = (property.get)(component),
                }
                changed(name, value);
            }
        }
    }

    /// The switch as [`Registered::read`] writes it behind the properties. `None` if it is another one than in `rest`,
    /// and what else is in there otherwise.
    fn without_switch<'a>(&self, world: &World, id: ComponentId, rest: &'a Props) -> Option<&'a Props> {
        if self.knows("Enabled") {
            return Some(rest);
        }
        let on = world.is_enabled(id) != Some(false);
        match rest.split_last() {
            Some(((name, Value::Bool(was)), before)) if name == "Enabled" => (*was == on).then_some(before),
            _ => on.then_some(rest),
        }
    }

    /// Brings that switch up to date. `false` if there is something else in `rest`.
    fn renew_switch(&self, world: &World, id: ComponentId, rest: &mut Props, changed: &mut dyn FnMut(&str, &Value)) -> bool {
        let on = world.is_enabled(id) != Some(false);
        match rest {
            [] => on || self.knows("Enabled"),
            [(name, Value::Bool(was))] if name == "Enabled" => {
                if *was != on {
                    *was = on;
                    changed("Enabled", &Value::Bool(on));
                }
                true
            }
            _ => false,
        }
    }

    /// `full_name` is what scenes write as `type` (`Namespace.Name`); the part after the last
    /// `.` is its short name.
    pub fn new(full_name: impl Into<String>, make: impl Fn() -> T + 'static) -> Self {
        Self {
            full_name: full_name.into(),
            category: String::new(),
            make: Box::new(make),
            properties: Vec::new(),
            virtuals: Vec::new(),
            leading: None,
            finish: None,
            attach: None,
            extra: None,
            extra_same: None,
            #[cfg(feature = "nanite")]
            said: None,
        }
    }

    /// The value of the property with this whole name, for code that has a component and no world around it.
    #[cfg(feature = "nanite")]
    pub(crate) fn value_of(&self, component: &T, name: &str) -> Option<Value> {
        self.properties.iter().find(|property| property.info.name == name).map(|property| (property.get)(component))
    }

    /// Every property with its value, for code that has a component and no world around it.
    #[cfg(feature = "nanite")]
    pub(crate) fn with_values(&self, component: &T) -> impl Iterator<Item = (PropertyInfo, Value)> {
        self.properties.iter().map(|property| (property.info, (property.get)(component)))
    }

    /// Notes for each property whether somebody has set it: a bit in the order in which they were added. Setting the value that is
    /// there already counts too.
    #[cfg(feature = "nanite")]
    pub(crate) fn noted(mut self, said: fn(&T) -> u64, note: fn(&mut T, u64)) -> Self
    where
        T: 'static,
    {
        assert!(self.properties.len() <= 64, "a bit for each property");
        self.said = Some(said);
        for (at, property) in self.properties.iter_mut().enumerate() {
            let bit = 1 << at;
            let set = std::mem::replace(&mut property.set, Box::new(|_, _| Ok(())));
            property.set = Box::new(move |component, value| {
                set(component, value)?;
                note(component, said(component) | bit);
                Ok(())
            });
        }
        self
    }

    /// Copies the properties whose bits [`noted`](Self::noted) has set.
    #[cfg(feature = "nanite")]
    pub(crate) fn copy_noted(&self, from: &T, to: &mut T, bits: u64) {
        for (_, property) in self.properties.iter().enumerate().filter(|(at, _)| bits >> at & 1 != 0) {
            // It takes what it gave itself.
            let _ = (property.set)(to, &(property.get)(from));
        }
    }

    /// Sets that property. One that isn't there is an error, as a value of the wrong kind is.
    #[cfg(feature = "nanite")]
    pub(crate) fn give(&self, component: &mut T, name: &str, value: &Value) -> Result<(), String> {
        let property = self.properties.iter().find(|property| property.info.name == name);
        property.ok_or_else(|| "field not found".to_owned())?.assign(component, value, None)
    }

    /// The property that stands for several others and so is set before them, wherever in the
    /// file it is.
    pub(super) fn leading(mut self, name: &'static str) -> Self {
        self.leading = Some(name);
        self
    }

    /// Lets files name the layers of the project in the property `name`.
    pub(crate) fn layered(mut self, name: &str, used: LayerUse) -> Self {
        let property = self.properties.iter_mut().find(|p| p.info.name == name);
        property.expect("the property is there already").layers = Some(used);
        self
    }

    /// The group a tool lists the type under.
    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.category = category.into();
        self
    }

    pub(crate) fn property(
        mut self,
        name: &'static str,
        kind: PropertyKind,
        get: impl Fn(&T) -> Value + 'static,
        same: impl Fn(&T, &Value) -> bool + 'static,
        set: impl Fn(&mut T, &Value) -> Result<(), String> + 'static,
    ) -> Self {
        self.properties.push(Property {
            info: PropertyInfo { name, kind },
            group: group_of(name).map(|(group, _)| group),
            layers: None,
            get: Box::new(get),
            same: Box::new(same),
            write: None,
            set: Box::new(set),
        });
        self
    }

    /// How the property added last writes its numbers over older ones.
    fn numbers(mut self, write: impl Fn(&T, &mut [f32]) + 'static) -> Self {
        if let Some(property) = self.properties.last_mut() {
            property.write = Some(Box::new(write));
        }
        self
    }

    pub fn float(
        self,
        name: &'static str,
        get: impl Fn(&T) -> f32 + 'static,
        set: impl Fn(&mut T, f32) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Float,
            move |t| props::number_value(get(t)),
            // `number_value` prints and parses the float, which gives the same float back.
            move |t, v| matches!(v, Value::Number(n) if *n as f32 == read(t)),
            move |t, v| props::read_float(v).map(|n| set(t, n)),
        )
    }

    /// An angle, which `get` and `set` have in degrees.
    pub fn angle(
        self,
        name: &'static str,
        get: impl Fn(&T) -> f32 + 'static,
        set: impl Fn(&mut T, f32) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Angle,
            move |t| props::angle_value(get(t)),
            move |t, v| matches!(v, Value::Measure(n, Unit::Degrees) if *n as f32 == read(t)),
            move |t, v| props::read_angle(v).map(|n| set(t, n)),
        )
    }

    pub fn int(
        self,
        name: &'static str,
        get: impl Fn(&T) -> i32 + 'static,
        set: impl Fn(&mut T, i32) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Int,
            move |t| Value::Number(f64::from(get(t))),
            move |t, v| matches!(v, Value::Number(n) if *n == f64::from(read(t))),
            move |t, v| props::read_int(v).map(|n| set(t, n)),
        )
    }

    pub fn bool(
        self,
        name: &'static str,
        get: impl Fn(&T) -> bool + 'static,
        set: impl Fn(&mut T, bool) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Bool,
            move |t| Value::Bool(get(t)),
            move |t, v| matches!(v, Value::Bool(b) if *b == read(t)),
            move |t, v| props::read_bool(v).map(|b| set(t, b)),
        )
    }

    pub fn text(
        self,
        name: &'static str,
        get: impl Fn(&T) -> &str + 'static,
        set: impl Fn(&mut T, &str) + 'static,
    ) -> Self {
        self.string(name, PropertyKind::Text, get, set)
    }

    /// The path of a file in the project, which a tool lets one pick.
    pub fn asset(
        self,
        name: &'static str,
        get: impl Fn(&T) -> &str + 'static,
        set: impl Fn(&mut T, &str) + 'static,
    ) -> Self {
        self.string(name, PropertyKind::Asset, get, set)
    }

    fn string(
        self,
        name: &'static str,
        kind: PropertyKind,
        get: impl Fn(&T) -> &str + 'static,
        set: impl Fn(&mut T, &str) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            kind,
            move |t| Value::String(get(t).to_owned()),
            move |t, v| matches!(v, Value::String(s) if s == read(t)),
            move |t, v| props::read_text(v).map(|s| set(t, s)),
        )
    }

    pub fn vec2(
        self,
        name: &'static str,
        get: impl Fn(&T) -> Vec2 + 'static,
        set: impl Fn(&mut T, Vec2) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let (read, again) = (get.clone(), get.clone());
        self.property(
            name,
            PropertyKind::Vec2,
            move |t| props::vec2_value(get(t)),
            move |t, v| matches!(v, Value::Vector(x) if x[..] == read(t).to_array()),
            move |t, v| props::read_vec2(v).map(|x| set(t, x)),
        )
        .numbers(move |t, last| last.copy_from_slice(&again(t).to_array()))
    }

    pub fn vec3(
        self,
        name: &'static str,
        get: impl Fn(&T) -> Vec3 + 'static,
        set: impl Fn(&mut T, Vec3) + 'static,
    ) -> Self {
        self.three(name, PropertyKind::Vec3, get, set)
    }

    /// A rotation as `(pitch, yaw, roll)` in degrees.
    pub fn euler(
        self,
        name: &'static str,
        get: impl Fn(&T) -> Vec3 + 'static,
        set: impl Fn(&mut T, Vec3) + 'static,
    ) -> Self {
        self.three(name, PropertyKind::Euler, get, set)
    }

    fn three(
        self,
        name: &'static str,
        kind: PropertyKind,
        get: impl Fn(&T) -> Vec3 + 'static,
        set: impl Fn(&mut T, Vec3) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let (read, again) = (get.clone(), get.clone());
        self.property(
            name,
            kind,
            move |t| props::vec3_value(get(t)),
            move |t, v| matches!(v, Value::Vector(x) if x[..] == read(t).to_array()),
            move |t, v| props::read_vec3(v).map(|x| set(t, x)),
        )
        .numbers(move |t, last| last.copy_from_slice(&again(t).to_array()))
    }

    /// A number that may be left out, and then the engine works it out. One that is there has to be greater than `above`.
    pub fn maybe_float(
        self,
        name: &'static str,
        above: f32,
        get: impl Fn(&T) -> Option<f32> + 'static,
        set: impl Fn(&mut T, Option<f32>) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::MaybeFloat,
            move |t| get(t).map_or(Value::Null, props::number_value),
            move |t, v| match (v, read(t)) {
                (Value::Null, None) => true,
                (Value::Number(n), Some(own)) => *n as f32 == own,
                _ => false,
            },
            move |t, v| {
                let number = if *v == Value::Null { None } else { Some(props::read_float(v)?) };
                if number.is_some_and(|number| number <= above) {
                    return Err(too_small(above));
                }
                set(t, number);
                Ok(())
            },
        )
    }

    /// The same for a whole number.
    pub fn maybe_uint(
        self,
        name: &'static str,
        above: u32,
        get: impl Fn(&T) -> Option<u32> + 'static,
        set: impl Fn(&mut T, Option<u32>) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::MaybeInt,
            move |t| get(t).map_or(Value::Null, |n| Value::Number(f64::from(n))),
            move |t, v| match (v, read(t)) {
                (Value::Null, None) => true,
                (Value::Number(n), Some(own)) => *n == f64::from(own),
                _ => false,
            },
            move |t, v| {
                let number = if *v == Value::Null { None } else { Some(props::read_uint(v)?) };
                if number.is_some_and(|number| number <= above) {
                    return Err(too_small(above));
                }
                set(t, number);
                Ok(())
            },
        )
    }

    pub fn uint(
        self,
        name: &'static str,
        get: impl Fn(&T) -> u32 + 'static,
        set: impl Fn(&mut T, u32) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Int,
            move |t| Value::Number(f64::from(get(t))),
            move |t, v| matches!(v, Value::Number(n) if *n == f64::from(read(t))),
            move |t, v| props::read_uint(v).map(|n| set(t, n)),
        )
    }

    pub fn vec4(
        self,
        name: &'static str,
        get: impl Fn(&T) -> [f32; 4] + 'static,
        set: impl Fn(&mut T, [f32; 4]) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Vec4,
            move |t| Value::Vector(get(t).to_vec()),
            move |t, v| matches!(v, Value::Vector(x) if x[..] == read(t)),
            move |t, v| props::read_vec4(v).map(|x| set(t, x)),
        )
    }

    pub fn color(
        self,
        name: &'static str,
        get: impl Fn(&T) -> Color + 'static,
        set: impl Fn(&mut T, Color) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Color,
            move |t| props::color_value(get(t)),
            move |t, v| {
                let c = read(t);
                matches!(v, Value::Vector(x) if x[..] == [c.r, c.g, c.b, c.a])
            },
            move |t, v| props::read_color(v).map(|c| set(t, c)),
        )
    }

    /// One of `names`, written as its name, read by its name.
    pub fn choice(
        self,
        name: &'static str,
        names: &'static [&'static str],
        get: impl Fn(&T) -> usize + 'static,
        set: impl Fn(&mut T, usize) + 'static,
    ) -> Self {
        let get = Rc::new(get);
        let read = get.clone();
        self.property(
            name,
            PropertyKind::Choice(names),
            move |t| Value::String(names.get(get(t)).copied().unwrap_or_default().to_owned()),
            move |t, v| {
                let name = names.get(read(t)).copied().unwrap_or_default();
                matches!(v, Value::String(s) if s == name)
            },
            move |t, v| props::read_choice(v, names).map(|i| set(t, i)),
        )
    }

    /// A property the type accepts in a file but does not keep in the component itself: read by
    /// [`finish`](Self::finish) or [`attach`](Self::attach), written by [`extra`](Self::extra).
    pub fn accepts(mut self, name: &'static str, kind: PropertyKind) -> Self {
        self.virtuals.push(PropertyInfo { name, kind });
        self
    }

    /// Runs after the plain properties are set and before the component is added, with every
    /// authored property. Where `AssetPath` becomes a loaded sprite.
    pub fn finish(
        mut self,
        finish: impl Fn(&mut T, &mut SpawnContext<'_>, &Props) -> Result<(), String> + 'static,
    ) -> Self {
        self.finish = Some(Box::new(finish));
        self
    }

    /// Runs after the component is added, for what must sit beside it.
    pub fn attach(self, attach: impl Fn(&mut World, EntityId, &Props) + 'static) -> Self {
        self.attach_loading(move |world, id, _, authored| {
            attach(world, id, authored);
            Ok(())
        })
    }

    /// As [`attach`](Self::attach), for what loads through the scene's assets and may fail.
    pub fn attach_loading(
        mut self,
        attach: impl Fn(&mut World, EntityId, &mut SpawnContext<'_>, &Props) -> Result<(), String>
        + 'static,
    ) -> Self {
        self.attach = Some(Box::new(attach));
        self
    }

    /// Adds properties to what is written for a live component, read from beside it.
    pub fn extra(
        mut self,
        extra: impl Fn(&World, EntityId, &T, &mut Vec<(String, Value)>) + 'static,
    ) -> Self {
        self.extra = Some(Box::new(extra));
        self
    }

    /// Whether [`extra`](Self::extra) would write exactly these properties again, for a type
    /// that can tell without making them. Only a shortcut: without one they are made and compared.
    pub(super) fn extra_same(
        mut self,
        same: impl Fn(&World, EntityId, &T, &Props) -> bool + 'static,
    ) -> Self {
        self.extra_same = Some(Box::new(same));
        self
    }
}

/// The one of several components of a type that is meant.
#[derive(Clone, Copy)]
struct Only {
    id: ComponentId,
    /// Whether what isn't written goes back to the values from the start.
    anew: bool,
}

trait Registered {
    fn full_name(&self) -> &str;
    fn category(&self) -> &str;
    fn properties(&self) -> Vec<PropertyInfo>;
    fn knows(&self, property: &str) -> bool;
    /// Whether it is a component that another one shows as a part of itself, and none for a document.
    fn is_part(&self, _: &World, _: ComponentId) -> bool {
        false
    }
    fn takes_names(&self, _: &str) -> bool {
        false
    }
    fn add(
        &self,
        world: &mut World,
        id: EntityId,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    );
    /// Without `only` it is the first of its type on the entity.
    fn update(
        &self,
        world: &mut World,
        id: EntityId,
        only: Option<Only>,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) -> bool;
    fn read(&self, world: &World, owner: EntityId, id: ComponentId, part: Part)
    -> Option<Vec<(String, Value)>>;
    /// What a file has to say of it.
    fn written(&self, world: &World, owner: EntityId, id: ComponentId) -> Option<Vec<(String, Value)>> {
        self.read(world, owner, id, Part::Whole)
    }
    /// Whether [`read`](Self::read) would give `last` again, `None` when `id` is not of this type.
    fn unchanged(
        &self,
        world: &World,
        owner: EntityId,
        id: ComponentId,
        part: Part,
        last: &Props,
    ) -> Option<bool>;
    /// Brings `last`, which [`read`](Self::read) gave earlier, up to date and tells `changed` of each property
    /// that is another one now. `false` when it can't, and all of it has to be read again.
    fn reread(
        &self,
        world: &World,
        owner: EntityId,
        id: ComponentId,
        part: Part,
        last: &mut Props,
        changed: &mut dyn FnMut(&str, &Value),
    ) -> bool;
    fn set(
        &self,
        world: &mut World,
        owner: EntityId,
        id: ComponentId,
        property: &str,
        value: &Value,
        layers: Option<&[String]>,
    ) -> Option<Result<(), String>>;
}

impl<T: Component> Registered for ComponentType<T> {
    fn full_name(&self) -> &str {
        &self.full_name
    }

    fn category(&self) -> &str {
        &self.category
    }

    fn properties(&self) -> Vec<PropertyInfo> {
        self.properties
            .iter()
            .map(|p| p.info)
            .chain(self.virtuals.iter().copied())
            .collect()
    }

    fn knows(&self, property: &str) -> bool {
        self.properties
            .iter()
            .map(|p| p.info)
            .chain(self.virtuals.iter().copied())
            .any(|p| property_name_eq(p.name, property))
    }

    fn takes_names(&self, property: &str) -> bool {
        self.properties.iter().any(|p| {
            property_name_eq(p.info.name, property)
                && (p.layers.is_some() || matches!(p.info.kind, PropertyKind::Choice(_)))
        })
    }

    fn add(
        &self,
        world: &mut World,
        id: EntityId,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) {
        let mut value = (self.make)();
        let enabled = self
            .apply_fields(&mut value, ctx, authored, entity, strict, report)
            .unwrap_or(true);
        if let Some(component) = world.add(id, value)
            && !enabled
        {
            world.set_enabled(component, false);
        }
        if let Some(attach) = &self.attach
            && let Err(message) = attach(world, id, ctx, authored)
        {
            report
                .failures
                .push((entity.to_owned(), self.full_name.clone(), message));
        }
    }

    fn update(
        &self,
        world: &mut World,
        id: EntityId,
        only: Option<Only>,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) -> bool {
        let first = || world.entity(id)?.component_ids().find(|&cid| world.component::<T>(cid).is_some());
        let Some(cid) = only.map(|only| only.id).or_else(first) else {
            return false;
        };
        let Some(value) = world.component_mut::<T>(cid) else {
            return false;
        };
        if only.is_some_and(|only| only.anew) {
            *value = (self.make)();
        }
        let enabled = self.apply_fields(value, ctx, authored, entity, strict, report);
        if let Some(on) = enabled.or(only.filter(|only| only.anew).map(|_| true)) {
            world.set_enabled(cid, on);
        }
        if let Some(attach) = &self.attach
            && let Err(message) = attach(world, id, ctx, authored)
        {
            report
                .failures
                .push((entity.to_owned(), self.full_name.clone(), message));
        }
        true
    }

    fn read(
        &self,
        world: &World,
        owner: EntityId,
        id: ComponentId,
        part: Part,
    ) -> Option<Vec<(String, Value)>> {
        let component = world.component::<T>(id)?;
        let mut out: Vec<(String, Value)> = self.values(component, part).collect();
        if !part.has_switch() {
            return Some(out);
        }
        if let Some(extra) = &self.extra {
            extra(world, owner, component, &mut out);
        }
        if world.is_enabled(id) == Some(false) && !self.knows("Enabled") {
            out.push(("Enabled".into(), Value::Bool(false)));
        }
        Some(out)
    }

    #[cfg(feature = "nanite")]
    fn written(&self, world: &World, owner: EntityId, id: ComponentId) -> Option<Vec<(String, Value)>> {
        let mut out = self.read(world, owner, id, Part::Whole)?;
        if let Some(said) = self.said {
            let (bits, first) = (said(world.component::<T>(id)?), (self.make)());
            let mut at = 0;
            // What stands behind the properties, such as the switch, stays.
            out.retain(|(_, value)| {
                let is_said = self.properties.get(at).is_none_or(|property| bits >> at & 1 != 0 || !(property.same)(&first, value));
                at += 1;
                is_said
            });
        }
        Some(out)
    }

    fn unchanged(
        &self,
        world: &World,
        owner: EntityId,
        id: ComponentId,
        part: Part,
        last: &Props,
    ) -> Option<bool> {
        let component = world.component::<T>(id)?;
        let Some((plain, rest)) = last.split_at_checked(self.count(part)) else {
            return Some(false);
        };
        if !self.same(component, part, plain) {
            return Some(false);
        }
        if !part.has_switch() {
            return Some(rest.is_empty());
        }
        let Some(rest) = self.without_switch(world, id, rest) else { return Some(false) };
        Some(match (&self.extra, &self.extra_same) {
            (None, _) => rest.is_empty(),
            (Some(_), Some(same)) => same(world, owner, component, rest),
            (Some(extra), None) => {
                let mut now = Vec::new();
                extra(world, owner, component, &mut now);
                now == rest
            }
        })
    }

    fn reread(
        &self,
        world: &World,
        _: EntityId,
        id: ComponentId,
        part: Part,
        last: &mut Props,
        changed: &mut dyn FnMut(&str, &Value),
    ) -> bool {
        let Some(component) = world.component::<T>(id) else { return false };
        if self.extra.is_some() {
            return false;
        }
        let Some((plain, rest)) = last.split_at_mut_checked(self.count(part)) else { return false };
        if part.has_switch() && !self.renew_switch(world, id, rest, changed) {
            return false;
        }
        self.renew(component, part, plain, changed);
        true
    }

    fn set(
        &self,
        world: &mut World,
        _: EntityId,
        id: ComponentId,
        property: &str,
        value: &Value,
        layers: Option<&[String]>,
    ) -> Option<Result<(), String>> {
        world.component::<T>(id)?;
        let Some(p) = self
            .properties
            .iter()
            .find(|p| property_name_eq(p.info.name, property))
        else {
            // Every component can be switched off, as a scene file can.
            if property.eq_ignore_ascii_case("Enabled") && !self.knows(property) {
                return Some(props::read_bool(value).map(|on| {
                    world.set_enabled(id, on);
                }));
            }
            return Some(Err(format!(
                "{} has no property '{property}'",
                self.full_name
            )));
        };
        let component = world.component_mut::<T>(id)?;
        Some(p.assign(component, value, layers))
    }
}

/// A component and one beside it on the same entity, as one type: documents, tools and scripts see the fields of both, and
/// nobody has to keep the two in step. The second one is there as soon as one of its fields is set.
struct With<T: Component, U: Component> {
    main: ComponentType<T>,
    beside: ComponentType<U>,
}

impl<T: Component, U: Component> With<T, U> {
    fn found(world: &World, owner: EntityId) -> Option<ComponentId> {
        world.entity(owner)?.component_ids().find(|&id| world.component::<U>(id).is_some())
    }

    /// Runs `f` with the one beside it, or with what it would be.
    fn there<R>(&self, world: &World, owner: EntityId, f: impl FnOnce(&U) -> R) -> R {
        match Self::found(world, owner).and_then(|id| world.component::<U>(id)) {
            Some(there) => f(there),
            None => f(&(self.beside.make)()),
        }
    }

    /// The fields that are those of the one beside it.
    fn others(&self, authored: &Props) -> Vec<(String, Value)> {
        authored.iter().filter(|(name, _)| self.beside.knows(name)).cloned().collect()
    }

    fn set_others(
        &self,
        world: &mut World,
        owner: EntityId,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        report: &mut SpawnReport,
    ) {
        let others = self.others(authored);
        if !others.is_empty() && !self.beside.update(world, owner, None, ctx, &others, entity, true, report) {
            self.beside.add(world, owner, ctx, &others, entity, true, report);
        }
        Self::switch(world, owner);
    }

    /// Both are on or off together.
    fn switch(world: &mut World, owner: EntityId) {
        let Some(entity) = world.entity(owner) else { return };
        let main = entity.component_ids().find(|&id| world.component::<T>(id).is_some());
        let on = main.is_none_or(|id| world.is_enabled(id) != Some(false));
        if let Some(beside) = Self::found(world, owner)
            && world.is_enabled(beside) != Some(on)
        {
            world.set_enabled(beside, on);
        }
    }
}

impl<T: Component, U: Component> Registered for With<T, U> {
    fn full_name(&self) -> &str {
        self.main.full_name()
    }

    fn category(&self) -> &str {
        Registered::category(&self.main)
    }

    fn properties(&self) -> Vec<PropertyInfo> {
        self.main.properties().into_iter().chain(self.beside.properties()).collect()
    }

    fn knows(&self, property: &str) -> bool {
        self.main.knows(property) || self.beside.knows(property)
    }

    fn is_part(&self, world: &World, id: ComponentId) -> bool {
        world.component::<U>(id).is_some()
    }

    fn takes_names(&self, property: &str) -> bool {
        self.main.takes_names(property) || self.beside.takes_names(property)
    }

    fn add(
        &self,
        world: &mut World,
        id: EntityId,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) {
        let own: Vec<_> = authored.iter().filter(|(name, _)| !self.beside.knows(name)).cloned().collect();
        self.main.add(world, id, ctx, &own, entity, strict, report);
        self.set_others(world, id, ctx, authored, entity, report);
    }

    fn update(
        &self,
        world: &mut World,
        id: EntityId,
        only: Option<Only>,
        ctx: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        strict: bool,
        report: &mut SpawnReport,
    ) -> bool {
        // What stands beside it would keep its old values.
        if only.is_some_and(|only| only.anew) {
            return false;
        }
        let own: Vec<_> = authored.iter().filter(|(name, _)| !self.beside.knows(name)).cloned().collect();
        let is_there = self.main.update(world, id, only, ctx, &own, entity, strict, report);
        if is_there {
            self.set_others(world, id, ctx, authored, entity, report);
        }
        is_there
    }

    fn read(&self, world: &World, owner: EntityId, id: ComponentId, part: Part) -> Option<Vec<(String, Value)>> {
        let mut out = self.main.read(world, owner, id, part)?;
        // What stands behind the properties, the switch above all, stays there.
        let at = self.main.count(part);
        self.there(world, owner, |there| out.splice(at..at, self.beside.values(there, part)).for_each(drop));
        Some(out)
    }

    fn unchanged(&self, world: &World, owner: EntityId, id: ComponentId, part: Part, last: &Props) -> Option<bool> {
        let main = world.component::<T>(id)?;
        let split = last.split_at_checked(self.main.count(part));
        let split = split.and_then(|(own, rest)| Some((own, rest.split_at_checked(self.beside.count(part))?)));
        let Some((own, (others, rest))) = split else { return Some(false) };
        if !self.main.same(main, part, own) || !self.there(world, owner, |there| self.beside.same(there, part, others)) {
            return Some(false);
        }
        if !part.has_switch() {
            return Some(rest.is_empty());
        }
        Some(self.main.without_switch(world, id, rest).is_some_and(<[_]>::is_empty))
    }

    fn reread(
        &self,
        world: &World,
        owner: EntityId,
        id: ComponentId,
        part: Part,
        last: &mut Props,
        changed: &mut dyn FnMut(&str, &Value),
    ) -> bool {
        let Some(main) = world.component::<T>(id) else { return false };
        let Some((own, rest)) = last.split_at_mut_checked(self.main.count(part)) else { return false };
        let Some((others, rest)) = rest.split_at_mut_checked(self.beside.count(part)) else { return false };
        if part.has_switch() && !self.main.renew_switch(world, id, rest, changed) {
            return false;
        }
        self.main.renew(main, part, own, changed);
        self.there(world, owner, |there| self.beside.renew(there, part, others, changed));
        true
    }

    fn set(
        &self,
        world: &mut World,
        owner: EntityId,
        id: ComponentId,
        property: &str,
        value: &Value,
        layers: Option<&[String]>,
    ) -> Option<Result<(), String>> {
        if !self.beside.knows(property) {
            let set = self.main.set(world, owner, id, property, value, layers)?;
            Self::switch(world, owner);
            return Some(set);
        }
        world.component::<T>(id)?;
        let there = Self::found(world, owner).or_else(|| world.add(owner, (self.beside.make)()))?;
        Self::switch(world, owner);
        self.beside.set(world, owner, there, property, value, layers)
    }
}

/// What is known of the properties of a component that a factory adds.
#[derive(Clone, Debug, Default)]
pub struct RawFields {
    /// All of them. `None` when only the factory knows, and nothing is reported.
    pub all: Option<Vec<String>>,
    /// Those whose value is one of a few names, which documents write without quotes.
    pub named: Vec<String>,
}

/// How a component that a factory adds takes new values later.
pub struct RawUpdate {
    /// Whether the component is of this type.
    pub is: Box<dyn Fn(&World, ComponentId) -> bool>,
    pub set: Box<dyn Fn(&mut World, ComponentId, &Props) -> Result<(), String>>,
}

/// A type registered by name with a factory that does the adding itself.
struct RawComponent {
    name: String,
    fields: RawFields,
    factory: Factory,
    update: Option<RawUpdate>,
}

impl RawComponent {
    /// The names in `authored` that no field has.
    fn unknown<'a>(&'a self, authored: &'a Props) -> impl Iterator<Item = &'a String> {
        let unknown = |name: &&String| self.fields.all.as_ref().is_some_and(|all| !all.contains(name));
        authored.iter().map(|(name, _)| name).filter(unknown)
    }

    fn is(&self, world: &World, id: ComponentId) -> bool {
        self.update.as_ref().is_some_and(|update| (update.is)(world, id))
    }
}

impl Registered for RawComponent {
    fn full_name(&self) -> &str {
        &self.name
    }

    fn category(&self) -> &str {
        ""
    }

    fn properties(&self) -> Vec<PropertyInfo> {
        Vec::new()
    }

    fn knows(&self, _: &str) -> bool {
        true
    }

    fn takes_names(&self, property: &str) -> bool {
        self.fields.named.iter().any(|name| name == property)
    }

    fn add(
        &self,
        world: &mut World,
        id: EntityId,
        _: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        _: bool,
        report: &mut SpawnReport,
    ) {
        for name in self.unknown(authored) {
            report.unknown_properties.push(format!("{entity}: {}.{name}", self.name));
        }
        if let Err(message) = (self.factory)(world, id, authored) {
            report
                .failures
                .push((entity.to_owned(), self.name.clone(), message));
        }
    }

    fn update(
        &self,
        world: &mut World,
        id: EntityId,
        only: Option<Only>,
        _: &mut SpawnContext<'_>,
        authored: &Props,
        entity: &str,
        _: bool,
        report: &mut SpawnReport,
    ) -> bool {
        // Nobody knows what its fields are from the start.
        if only.is_some_and(|only| only.anew) {
            return false;
        }
        let first = || world.entity(id)?.component_ids().find(|&cid| self.is(world, cid));
        let which = only.map_or_else(first, |only| Some(only.id).filter(|&cid| self.is(world, cid)));
        let (Some(cid), Some(update)) = (which, &self.update) else { return false };
        for name in self.unknown(authored) {
            report.unknown_properties.push(format!("{entity}: {}.{name}", self.name));
        }
        if let Err(message) = (update.set)(world, cid, authored) {
            report.failures.push((entity.to_owned(), self.name.clone(), message));
        }
        true
    }

    fn read(&self, _: &World, _: EntityId, _: ComponentId, _: Part) -> Option<Vec<(String, Value)>> {
        None
    }

    // Nobody reads its values, so none of them can be another one.
    fn unchanged(&self, world: &World, _: EntityId, id: ComponentId, _: Part, _: &Props) -> Option<bool> {
        self.is(world, id).then_some(true)
    }

    fn reread(&self, _: &World, _: EntityId, _: ComponentId, _: Part, _: &mut Props, _: &mut dyn FnMut(&str, &Value)) -> bool {
        false
    }

    fn set(
        &self,
        world: &mut World,
        _: EntityId,
        id: ComponentId,
        property: &str,
        value: &Value,
        _: Option<&[String]>,
    ) -> Option<Result<(), String>> {
        let update = self.update.as_ref().filter(|update| (update.is)(world, id))?;
        let field = [(property.to_owned(), value.clone())];
        Some(match self.unknown(&field).next() {
            Some(name) => Err(format!("{} has no field {name}", self.name)),
            None => (update.set)(world, id, &field),
        })
    }
}

/// A registered component type, for listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentInfo {
    pub full_name: String,
    pub short_name: String,
    pub category: String,
}

/// Why a type name did not name one type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    Unknown,
    /// A short name that more than one registered type has: the full names it could be.
    Ambiguous(Vec<String>),
}

pub(crate) fn short_of(name: &str) -> &str {
    name.rsplit(['.', ':']).next().unwrap_or(name)
}

fn resolve<'a>(
    mut names: impl Iterator<Item = &'a str> + Clone,
    wanted: &str,
) -> Result<usize, ResolveError> {
    if let Some(i) = names.clone().position(|n| n == wanted) {
        return Ok(i);
    }
    if let Some(i) = names.clone().position(|n| n.eq_ignore_ascii_case(wanted)) {
        return Ok(i);
    }
    if wanted.contains(['.', ':']) {
        return Err(ResolveError::Unknown);
    }
    let matches: Vec<(usize, &str)> = names
        .by_ref()
        .enumerate()
        .filter(|(_, n)| short_of(n).eq_ignore_ascii_case(wanted))
        .collect();
    match matches.as_slice() {
        [] => Err(ResolveError::Unknown),
        [(i, _)] => Ok(*i),
        many => Err(ResolveError::Ambiguous(
            many.iter().map(|(_, n)| (*n).to_owned()).collect(),
        )),
    }
}

fn ambiguous(wanted: &str, names: &[String]) -> String {
    format!(
        "component type '{wanted}' is ambiguous: {}. Use the full name.",
        names.join(", ")
    )
}

/// The types a document may use.
#[derive(Default)]
pub struct Registry {
    components: Vec<Box<dyn Registered>>,
    layers: Option<Rc<[String]>>,
}

impl Registry {
    /// The layers of the project, as `project.hor` lists them. Documents name them after this, and a name
    /// that is not among them is reported.
    pub fn set_layers(&mut self, names: impl IntoIterator<Item = String>) {
        self.layers = Some(names.into_iter().collect());
    }

    pub fn layers(&self) -> &[String] {
        self.layers.as_deref().unwrap_or_default()
    }

    /// The number of the layer `name`, from 1 on.
    pub fn layer_number(&self, name: &str) -> Result<u32, String> {
        layers::number_of(self.layers.as_deref(), name)
    }

    /// An empty registry: every `type` a document uses is reported as unknown until registered.
    pub fn new() -> Self {
        Self::default()
    }

    /// A registry with the engine's own 2D types: [`SpawnPoint2D`](super::SpawnPoint2D), sprite,
    /// sprite animator, text and (with `gameplay`) rigid body components, and the entity types
    /// that bundle them. See `builtins` for the names.
    pub fn standard() -> Self {
        let mut registry = Self::new();
        super::builtins::register(&mut registry);
        registry
    }

    /// Registers a component type. A type of the same full name is replaced.
    pub fn register<T: Component>(&mut self, component: ComponentType<T>) -> &mut Self {
        self.insert(Box::new(component))
    }

    /// Registers `main` with the fields of a component beside it. That one is no type of its own then.
    #[cfg_attr(not(feature = "nanite"), allow(dead_code))]
    pub(crate) fn register_with<T: Component, U: Component>(
        &mut self,
        main: ComponentType<T>,
        beside: ComponentType<U>,
    ) -> &mut Self {
        debug_assert!(main.extra.is_none() && beside.extra.is_none(), "nobody would write it");
        self.insert(Box::new(With { main, beside }))
    }

    /// What a document says of a component, with the whole names of what it has in groups.
    fn flat<'a>(&self, component: usize, authored: &'a Props) -> Cow<'a, Props> {
        let component = &self.components[component];
        let mut groups = None;
        let mut is_group = |name: &str| {
            let groups = groups.get_or_insert_with(|| {
                let names = component.properties().into_iter().filter_map(|property| group_of(property.name));
                names.map(|(group, _)| group).collect::<Vec<&'static str>>()
            });
            groups.contains(&name)
        };
        if !authored.iter().any(|(name, value)| matches!(value, Value::Object(_)) && is_group(name)) {
            return Cow::Borrowed(authored);
        }
        let mut out = Vec::with_capacity(authored.len());
        for (name, value) in authored {
            match value {
                Value::Object(fields) if is_group(name) => {
                    out.extend(fields.iter().map(|(field, value)| (format!("{name}.{field}"), value.clone())));
                }
                _ => out.push((name.clone(), value.clone())),
            }
        }
        Cow::Owned(out)
    }

    /// The groups that a component type has its properties in, in their order.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    pub(crate) fn groups(&self, type_name: &str) -> Vec<&'static str> {
        let mut groups = Vec::new();
        for property in self.properties(type_name).unwrap_or_default() {
            if let Some((group, _)) = group_of(property.name)
                && !groups.contains(&group)
            {
                groups.push(group);
            }
        }
        groups
    }

    fn insert(&mut self, component: Box<dyn Registered>) -> &mut Self {
        match self
            .components
            .iter()
            .position(|c| c.full_name() == component.full_name())
        {
            Some(i) => self.components[i] = component,
            None => self.components.push(component),
        }
        self
    }

    /// Removes a component type by full name. Whether there was one.
    pub fn unregister(&mut self, full_name: &str) -> bool {
        let before = self.components.len();
        self.components.retain(|c| c.full_name() != full_name);
        self.components.len() != before
    }

    /// A component `type` whose factory adds the component itself, with the authored
    /// `properties`. It cannot be listed or written back.
    pub fn component(
        &mut self,
        type_name: impl Into<String>,
        factory: impl Fn(&mut World, EntityId, &Props) -> Result<(), String> + 'static,
    ) -> &mut Self {
        self.component_with_fields(type_name, RawFields::default(), factory)
    }

    /// [`component`](Self::component) with what is known of its properties.
    pub fn component_with_fields(
        &mut self,
        type_name: impl Into<String>,
        fields: RawFields,
        factory: impl Fn(&mut World, EntityId, &Props) -> Result<(), String> + 'static,
    ) -> &mut Self {
        self.insert(Box::new(RawComponent {
            name: type_name.into(),
            fields,
            factory: Box::new(factory),
            update: None,
        }))
    }

    /// The same for a component that takes new values while the game runs, as an editor sends them.
    pub fn component_with_update(
        &mut self,
        type_name: impl Into<String>,
        fields: RawFields,
        factory: impl Fn(&mut World, EntityId, &Props) -> Result<(), String> + 'static,
        update: RawUpdate,
    ) -> &mut Self {
        self.insert(Box::new(RawComponent {
            name: type_name.into(),
            fields,
            factory: Box::new(factory),
            update: Some(update),
        }))
    }

    fn component_index(&self, type_name: &str) -> Result<usize, ResolveError> {
        resolve(self.components.iter().map(|c| c.full_name()), type_name)
    }

    /// What a document calls a component type: `Sprite2D`, say, and not its full name.
    pub(crate) fn written_name<'a>(&'a self, type_name: &'a str) -> &'a str {
        self.resolve_component(type_name).map_or(type_name, short_of)
    }

    /// Whether a property is one of a few names or a layer, which documents write without quotes.
    pub(crate) fn takes_names(&self, type_name: &str, property: &str) -> bool {
        self.component_index(type_name).is_ok_and(|i| self.components[i].takes_names(property))
    }

    /// Whether `type_name` (full, or an unambiguous short name) is a registered component type.
    pub fn is_registered(&self, type_name: &str) -> bool {
        self.resolve_component(type_name).is_ok()
    }

    /// The registered component type `type_name` means.
    pub fn resolve_component(&self, type_name: &str) -> Result<&str, ResolveError> {
        self.component_index(type_name)
            .map(|i| self.components[i].full_name())
    }

    /// Every registered component type, by category then name.
    pub fn components(&self) -> Vec<ComponentInfo> {
        let mut list: Vec<ComponentInfo> = self
            .components
            .iter()
            .map(|c| ComponentInfo {
                full_name: c.full_name().to_owned(),
                short_name: short_of(c.full_name()).to_owned(),
                category: c.category().to_owned(),
            })
            .collect();
        list.sort_by(|a, b| (&a.category, &a.full_name).cmp(&(&b.category, &b.full_name)));
        list
    }

    /// The properties of a component type, `None` when it is not registered.
    pub fn properties(&self, type_name: &str) -> Option<Vec<PropertyInfo>> {
        let i = self.component_index(type_name).ok()?;
        Some(self.components[i].properties())
    }

    /// Whether a registered component type accepts `property` (case-insensitive).
    pub fn component_knows(&self, type_name: &str, property: &str) -> bool {
        self.component_index(type_name)
            .is_ok_and(|i| self.components[i].knows(property))
    }

    /// Updates the first existing component of `type_name` on `id` in place, or adds a new one
    /// when `id` does not yet have it (matching C# `HidlScene.LoadInto` reload semantics).
    pub fn update_or_add_component(
        &self,
        world: &mut World,
        id: EntityId,
        ctx: &mut SpawnContext<'_>,
        type_name: &str,
        authored: &Props,
        report: &mut SpawnReport,
    ) {
        let entity = world.entity(id).map(|e| e.name.clone()).unwrap_or_default();
        ctx.layers.clone_from(&self.layers);
        match self.component_index(type_name) {
            Ok(i) => {
                let authored = &*self.flat(i, authored);
                if !self.components[i].update(world, id, None, ctx, authored, &entity, true, report) {
                    self.components[i].add(world, id, ctx, authored, &entity, true, report);
                }
            }
            Err(ResolveError::Unknown) => report.unknown_components.push(type_name.to_owned()),
            Err(ResolveError::Ambiguous(names)) => report.failures.push((
                entity,
                type_name.to_owned(),
                ambiguous(type_name, &names),
            )),
        }
    }

    /// Gives new values to this one component of an entity that may have several of its type, and leaves it where it is. With `anew` the
    /// properties that aren't written have the values from the start again. `false` if it can't be done, and then nothing has changed.
    #[allow(clippy::too_many_arguments)]
    pub fn update_component(
        &self,
        world: &mut World,
        component: ComponentId,
        ctx: &mut SpawnContext<'_>,
        type_name: &str,
        authored: &Props,
        anew: bool,
        report: &mut SpawnReport,
    ) -> bool {
        let Ok(i) = self.component_index(type_name) else { return false };
        let entity = world.entity(component.owner).map(|entity| entity.name.clone()).unwrap_or_default();
        ctx.layers.clone_from(&self.layers);
        let only = Some(Only { id: component, anew });
        self.components[i].update(world, component.owner, only, ctx, &self.flat(i, authored), &entity, true, report)
    }

    /// Adds a component of `type_name` to `id`, `authored` properties applied. Problems go to
    /// `report`; nothing is added for a type that is unknown or ambiguous.
    pub fn add_component(
        &self,
        world: &mut World,
        id: EntityId,
        ctx: &mut SpawnContext<'_>,
        type_name: &str,
        authored: &Props,
        report: &mut SpawnReport,
    ) {
        let entity = world.entity(id).map(|e| e.name.clone()).unwrap_or_default();
        ctx.layers.clone_from(&self.layers);
        match self.component_index(type_name) {
            Ok(i) => self.components[i].add(world, id, ctx, &self.flat(i, authored), &entity, true, report),
            Err(ResolveError::Unknown) => report.unknown_components.push(type_name.to_owned()),
            Err(ResolveError::Ambiguous(names)) => report.failures.push((
                entity,
                type_name.to_owned(),
                ambiguous(type_name, &names),
            )),
        }
    }

    /// The registered components of an entity as documents write them, and how many of its
    /// components no type is registered for (those cannot be written).
    pub fn read_components(&self, world: &World, id: EntityId) -> (Vec<ComponentSpec>, usize) {
        self.read_with(world, id, |component, cid| component.read(world, id, cid, Part::Whole))
    }

    /// The same for a file. A component that knows which of its fields somebody has set is written with these and with those that
    /// have another value than at first. All of them would hide what the material file says, once the scene is loaded again.
    pub(super) fn written_components(&self, world: &World, id: EntityId) -> (Vec<ComponentSpec>, usize) {
        self.read_with(world, id, |component, cid| component.written(world, id, cid))
    }

    fn read_with(
        &self,
        world: &World,
        id: EntityId,
        read: impl Fn(&dyn Registered, ComponentId) -> Option<Vec<(String, Value)>>,
    ) -> (Vec<ComponentSpec>, usize) {
        let mut specs = Vec::new();
        let mut skipped = 0;
        let Some(entity) = world.entity(id) else {
            return (specs, skipped);
        };
        for cid in entity.component_ids() {
            match self
                .components
                .iter()
                .find_map(|c| read(&**c, cid).map(|p| (c.full_name(), p)))
            {
                Some((name, properties)) => specs.push(ComponentSpec {
                    name: String::new(),
                    type_name: name.to_owned(),
                    properties: in_groups(properties),
                    quoted: Vec::new(),
                }),
                None if self.components.iter().any(|c| c.is_part(world, cid)) => {}
                None => skipped += 1,
            }
        }
        (specs, skipped)
    }

    /// The components of an entity as they are now, to be compared by [`is_as_remembered`](Self::is_as_remembered).
    pub(crate) fn remember(&self, world: &World, id: EntityId) -> Remembered {
        let Some(entity) = world.entity(id) else { return Remembered::default() };
        let read = |cid| {
            let mut all = self.components.iter().enumerate();
            all.find_map(|(slot, component)| Some((slot, component.read(world, id, cid, Part::Whole)?)))
        };
        Remembered(entity.component_ids().map(|cid| (cid, read(cid))).collect())
    }

    /// Whether [`read_components`](Self::read_components) would say the same as when they were remembered. It makes no
    /// property values to find out, so asking a whole scene costs little.
    pub(crate) fn is_as_remembered(&self, world: &World, id: EntityId, last: &Remembered) -> bool {
        let Some(entity) = world.entity(id) else { return false };
        entity.component_ids().eq(last.0.iter().map(|(cid, _)| *cid))
            && last.0.iter().all(|(cid, last)| {
                let Some((slot, last)) = last else { return true };
                self.components.get(*slot).is_some_and(|c| c.unchanged(world, id, *cid, Part::Whole, last) == Some(true))
            })
    }

    /// Every property of the first component of `type_name` on `id` with its value as a document writes it. One in a group
    /// has its whole name.
    pub fn read_component(
        &self,
        world: &World,
        id: EntityId,
        type_name: &str,
    ) -> Option<Vec<(String, Value)>> {
        self.read_component_at(world, id, self.component_index(type_name).ok()?, 0, Part::Whole)
    }

    /// Where the type `type_name` means is kept, for a caller that reads it every tick and
    /// would rather not look the name up each time. Good until a type is registered or removed.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    pub(crate) fn component_slot(&self, type_name: &str) -> Option<usize> {
        self.component_index(type_name).ok()
    }

    /// [`read_component`](Self::read_component) by [`component_slot`](Self::component_slot), of the component of that
    /// type that `nth` says, counted from 0 in the order the document has them.
    pub(crate) fn read_component_at(
        &self,
        world: &World,
        id: EntityId,
        slot: usize,
        nth: usize,
        part: Part,
    ) -> Option<Vec<(String, Value)>> {
        let component = self.components.get(slot)?;
        world
            .entity(id)?
            .component_ids()
            .filter_map(|cid| component.read(world, id, cid, part))
            .nth(nth)
    }

    /// Whether [`read_component_at`](Self::read_component_at) would give `last` again. It makes
    /// no property values to find out, `None` when the entity has no such component.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    pub(crate) fn component_unchanged(
        &self,
        world: &World,
        id: EntityId,
        slot: usize,
        nth: usize,
        part: Part,
        last: &Props,
    ) -> Option<bool> {
        let component = self.components.get(slot)?;
        world
            .entity(id)?
            .component_ids()
            .filter_map(|cid| component.unchanged(world, id, cid, part, last))
            .nth(nth)
    }

    /// Brings what [`read_component_at`](Self::read_component_at) gave earlier up to date and tells `changed` of
    /// each property that is another one now. `false` when all of it has to be read again.
    #[cfg_attr(not(feature = "scripting"), allow(dead_code))]
    pub(crate) fn reread_component(
        &self,
        world: &World,
        id: EntityId,
        slot: usize,
        nth: usize,
        part: Part,
        last: &mut Props,
        changed: &mut dyn FnMut(&str, &Value),
    ) -> bool {
        let (Some(component), Some(entity)) = (self.components.get(slot), world.entity(id)) else { return false };
        let mut all = entity.component_ids();
        if nth == 0 {
            return all.any(|cid| component.reread(world, id, cid, part, last, changed));
        }
        let which = all.filter(|cid| component.unchanged(world, id, *cid, part, &[]).is_some()).nth(nth);
        which.is_some_and(|cid| component.reread(world, id, cid, part, last, changed))
    }

    /// Sets one property of the first component of `type_name` on `id`.
    pub fn set_property(
        &self,
        world: &mut World,
        id: EntityId,
        type_name: &str,
        property: &str,
        value: &Value,
    ) -> Result<(), String> {
        self.set_property_of(world, id, type_name, 0, property, value)
    }

    /// Sets one property of a component of `type_name` on `id` that may have several, counted from 0 in the order
    /// the document has them.
    pub fn set_property_of(
        &self,
        world: &mut World,
        id: EntityId,
        type_name: &str,
        nth: usize,
        property: &str,
        value: &Value,
    ) -> Result<(), String> {
        let index = self.component_index(type_name).map_err(
            |e| match e {
                ResolveError::Unknown => format!("component type '{type_name}' not found"),
                ResolveError::Ambiguous(names) => ambiguous(type_name, &names),
            },
        )?;
        let component = &self.components[index];
        let cid = world
            .entity(id)
            .ok_or_else(|| "the entity no longer exists".to_owned())?
            .component_ids()
            .filter(|cid| component.unchanged(world, id, *cid, Part::Whole, &[]).is_some())
            .nth(nth);
        let mut set = |property: &str, value: &Value| {
            cid.and_then(|cid| component.set(world, id, cid, property, value, self.layers.as_deref()))
                .unwrap_or_else(|| Err(format!("the entity has no {}", component.full_name())))
        };
        let Value::Object(_) = value else { return set(property, value) };
        let one = [(property.to_owned(), value.clone())];
        self.flat(index, &one).iter().try_for_each(|(property, value)| set(property, value))
    }

    /// How many components of `type_name` are on `id`.
    pub fn count_components(&self, world: &World, id: EntityId, type_name: &str) -> usize {
        self.components_of(world, id, type_name).count()
    }

    /// The components of `type_name` on `id`, in the order the document has them.
    pub(crate) fn components_of(
        &self,
        world: &World,
        id: EntityId,
        type_name: &str,
    ) -> impl Iterator<Item = ComponentId> {
        let component = self.component_index(type_name).ok().map(|index| &self.components[index]);
        let all = world.entity(id).into_iter().flat_map(|entity| entity.component_ids());
        all.filter(move |cid| component.is_some_and(|c| c.unchanged(world, id, *cid, Part::Whole, &[]).is_some()))
    }

    /// The current value of one property of the first component of `type_name` on `id`.
    pub fn get_property(
        &self,
        world: &World,
        id: EntityId,
        type_name: &str,
        property: &str,
    ) -> Option<Value> {
        let index = self.component_index(type_name).ok()?;
        let component = &self.components[index];
        world.entity(id)?.component_ids().find_map(|cid| {
            component
                .read(world, id, cid, Part::Whole)?
                .into_iter()
                .find(|(k, _)| property_name_eq(k, property))
                .map(|(_, v)| v)
        })
    }
}

/// The filter a sprite's images load with: `Smooth` true is linear, otherwise nearest (pixels).
pub(crate) fn filter_for(smooth: bool) -> Filter {
    if smooth {
        Filter::Linear
    } else {
        Filter::Nearest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Lamp {
        size: Vec3,
        turn: Vec3,
        model: String,
    }

    impl Component for Lamp {}

    #[test]
    fn an_angle_is_written_with_its_unit() {
        let mut registry = Registry::new();
        registry.register(ComponentType::new("Test.Lamp", Lamp::default).angle("Open", |l| l.turn.x, |l, v| l.turn.x = v));
        let mut world = World::new();
        let id = world.spawn("lamp");
        world.add(id, Lamp::default()).unwrap();
        let mut set = |value| registry.set_property(&mut world, id, "Lamp", "open", &value);
        set(Value::Measure(0.1, Unit::Degrees)).unwrap();
        assert!(set(Value::Number(60.0)).unwrap_err().contains("the unit deg: 60deg"));
        assert!(set(Value::Measure(60.0, Unit::Seconds)).unwrap_err().contains("such as 90deg"));
        assert_eq!(world.get::<Lamp>(id).unwrap().turn.x, 0.1);
        let written = registry.read_component(&world, id, "Lamp").unwrap();
        assert_eq!(horizon_hidl::write_value(&written[0].1), "0.1deg");
        let slot = registry.component_index("Lamp").unwrap();
        assert_eq!(registry.component_unchanged(&world, id, slot, 0, Part::Whole, &written), Some(true));
    }

    #[test]
    fn a_component_has_vec3_euler_and_asset_properties() {
        let mut registry = Registry::new();
        registry.register(
            ComponentType::new("Test.Lamp", Lamp::default)
                .vec3("Size", |l| l.size, |l, v| l.size = v)
                .euler("Turn", |l| l.turn, |l, v| l.turn = v)
                .asset("Model", |l| &l.model, |l, v| l.model = v.to_owned()),
        );
        let kinds: Vec<_> = registry.properties("Lamp").unwrap().iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [PropertyKind::Vec3, PropertyKind::Euler, PropertyKind::Asset]);

        let authored = [
            ("size".to_owned(), Value::Vector(vec![1.0, 2.0, 3.0])),
            ("turn".to_owned(), Value::Vector(vec![-90.0, 0.5, 0.0])),
            ("model".to_owned(), Value::String("models/lamp.glb".into())),
        ];
        let mut world = World::new();
        let id = world.spawn("lamp");
        let mut report = SpawnReport::default();
        registry.add_component(&mut world, id, &mut SpawnContext::new(None), "Lamp", &authored, &mut report);
        assert!(report.is_clean(), "{report:?}");
        let written = registry.read_component(&world, id, "Lamp").unwrap();
        assert!(written.iter().zip(&authored).all(|((_, a), (_, b))| a == b), "{written:?}");
        let slot = registry.component_index("Lamp").unwrap();
        assert_eq!(registry.component_unchanged(&world, id, slot, 0, Part::Whole, &written), Some(true));

        let mut set = |name: &str, value| registry.set_property(&mut world, id, "Lamp", name, &value);
        for numbers in [vec![1.0, 2.0], vec![1.0; 4]] {
            assert!(set("size", Value::Vector(numbers)).unwrap_err().contains("three numbers"));
        }
        assert!(set("model", Value::Number(1.0)).is_err());
        set("turn", Value::Vector(vec![0.0, 180.0, 0.0])).unwrap();
        assert_eq!(registry.component_unchanged(&world, id, slot, 0, Part::Whole, &written), Some(false));
        assert_eq!(world.get::<Lamp>(id).unwrap().turn, Vec3::new(0.0, 180.0, 0.0));
    }

    /// An editor changes the second of two lamps where it is, and a field that is taken out of the text has its first value again.
    #[test]
    fn one_of_several_components_gets_new_values() {
        let mut registry = Registry::new();
        let lamp = ComponentType::new("Test.Lamp", Lamp::default).vec3("Size", |l| l.size, |l, v| l.size = v);
        registry.register(lamp.euler("Turn", |l| l.turn, |l, v| l.turn = v));
        let mut world = World::new();
        let id = world.spawn("lamps");
        let lamps = [(); 2].map(|()| world.add(id, Lamp::default()).unwrap());
        let value = |x: f32| Value::Vector(vec![x, 0.0, 0.0]);
        let (mut ctx, mut report) = (SpawnContext::new(None), SpawnReport::default());
        let mut change = |world: &mut World, lamp, fields: &[(String, Value)], anew| {
            registry.update_component(world, lamp, &mut ctx, "Lamp", fields, anew, &mut report)
        };
        let all = [("size".to_owned(), value(2.0)), ("turn".to_owned(), value(45.0)), ("enabled".to_owned(), Value::Bool(false))];
        assert!(change(&mut world, lamps[1], &all, false));
        let of = |world: &World, lamp| world.component::<Lamp>(lamp).map(|lamp| (lamp.size.x, lamp.turn.x)).unwrap();
        let first = of(&world, lamps[0]);
        assert_eq!((of(&world, lamps[1]), world.is_enabled(lamps[1])), ((2.0, 45.0), Some(false)));
        assert!(change(&mut world, lamps[1], &all[..1], false));
        assert_eq!(of(&world, lamps[1]), (2.0, 45.0), "what isn't written stays");
        assert!(change(&mut world, lamps[1], &all[..1], true));
        assert_eq!((of(&world, lamps[1]), world.is_enabled(lamps[1])), ((2.0, first.1), Some(true)));
        assert_eq!(of(&world, lamps[0]), first);
        world.remove(lamps[1]);
        assert!(!change(&mut world, lamps[1], &all, false), "it is gone");
        assert!(report.is_clean(), "{report:?}");
    }

    /// `Enabled` belongs to every component without one of its own. A list that names it stays comparable.
    #[test]
    fn any_component_can_be_switched_off_by_name() {
        let mut registry = Registry::new();
        registry.register(ComponentType::new("Test.Lamp", Lamp::default).vec3("Size", |l| l.size, |l, v| l.size = v));
        let mut world = World::new();
        let id = world.spawn("lamp");
        let lamp = world.add(id, Lamp::default()).unwrap();
        let slot = registry.component_index("Lamp").unwrap();
        let mut known = registry.read_component(&world, id, "Lamp").unwrap();
        known.push(("Enabled".into(), Value::Bool(true)));
        assert_eq!(registry.component_unchanged(&world, id, slot, 0, Part::Whole, &known), Some(true));

        registry.set_property(&mut world, id, "Lamp", "enabled", &Value::Bool(false)).unwrap();
        assert_eq!(world.is_enabled(lamp), Some(false));
        assert_eq!(registry.component_unchanged(&world, id, slot, 0, Part::Whole, &known), Some(false));
        let mut told = Vec::new();
        assert!(registry.reread_component(&world, id, slot, 0, Part::Whole, &mut known, &mut |name, value| {
            told.push((name.to_owned(), value.clone()));
        }));
        assert_eq!(told, [("Enabled".to_owned(), Value::Bool(false))]);
        assert_eq!(known, registry.read_component(&world, id, "Lamp").unwrap());
        assert!(registry.set_property(&mut world, id, "Lamp", "Enabled", &Value::String("on".into())).is_err());
    }
}

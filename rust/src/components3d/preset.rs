//! Files with some fields of a component and their values: presets of an [`Environment3D`](super::Environment3D), which a scene can
//! go over to, and materials for a [`Material3D`](super::Material3D). Fields have the names of the registry, `fog.density`, so one
//! rule per kind of value is enough for all of them.

use crate::hidl::{Value, documents::{PresetKind, read_preset}};
use crate::render3d::mix_kelvin;

/// So many presets can build on each other. More of them go round in a circle.
const MOST_BASES: usize = 16;

/// What such a file sets. All else stays as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldSet3D {
    pub fields: Vec<(String, Value)>,
}

impl FieldSet3D {
    /// From the fields as a document has them, with an object for each group.
    pub fn new(fields: &[(String, Value)]) -> Self {
        let mut preset = Self::default();
        for (name, value) in fields {
            match value {
                Value::Object(group) => {
                    group.iter().for_each(|(field, value)| preset.set(format!("{name}.{field}"), value.clone()));
                }
                value => preset.set(name.clone(), value.clone()),
            }
        }
        preset
    }

    /// Reads the file at `path` with all it builds on. `file` gives the text of a file, and `named` the path of another one of this
    /// kind by its name, `overcast` for `environments.overcast`.
    pub fn load(
        kind: PresetKind,
        path: &str,
        mut file: impl FnMut(&str) -> Result<String, String>,
        named: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let (mut all, mut path) = (Self::default(), path.to_owned());
        for _ in 0..MOST_BASES {
            let read = read_preset(kind, &file(&path)?).map_err(|wrong| format!("{path}:{}:{}: {wrong}", wrong.line, wrong.column))?;
            let own = Self::new(&read.fields);
            let of_a_scene =
                |name: &&(String, Value)| kind == PresetKind::Environment && !name.0.contains('.') && !matches!(&*name.0, "time_of_day" | "day_length");
            if let Some((field, _)) = own.fields.iter().find(of_a_scene) {
                return Err(format!("{path}: presets have no field `{field}`. Set it on the `Environment3D` of a scene"));
            }
            all = all.on(&own);
            let Some(base) = read.base else { return Ok(all) };
            path = named(&base).ok_or_else(|| format!("{path}: `{}.{base}` not found", kind.list()))?;
        }
        Err(format!("{path}: it builds on itself"))
    }

    /// The value of a field, if the preset has one.
    pub fn get(&self, name: &str) -> Option<&Value> {
        self.fields.iter().find(|(field, _)| field == name).map(|(_, value)| value)
    }

    fn set(&mut self, name: String, value: Value) {
        match self.fields.iter_mut().find(|(field, _)| *field == name) {
            Some((_, there)) => *there = value,
            None => self.fields.push((name, value)),
        }
    }

    /// What a preset sets that builds on another one. Its own values win.
    pub fn on(self, base: &Self) -> Self {
        let mut all = base.clone();
        self.fields.into_iter().for_each(|(name, value)| all.set(name, value));
        all
    }
}

/// How far a change has come after a part of its time, both from 0 to 1. It begins and ends slowly.
pub fn eased(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// The value of a field on the way from one to another. Numbers, places and colors go straight, an angle and the time of day
/// the short way round, and the white temperature as light does. What has nothing between, such as a choice, a switch or a
/// file, changes over in the middle. So does the length of a day, because 0 is a day that stands still and not a short one.
pub fn between(field: &str, from: &Value, to: &Value, share: f32) -> Value {
    if share <= 0.0 {
        return from.clone();
    }
    if share >= 1.0 {
        return to.clone();
    }
    let part = f64::from(share);
    match (from, to) {
        (Value::Number(a), Value::Number(b)) if field != "day_length" => Value::Number(match field {
            "time_of_day" => short_way(*a, *b, 24.0, part).rem_euclid(24.0),
            "grading.white_temperature" => f64::from(mix_kelvin(*a as f32, *b as f32, share)),
            _ => a + (b - a) * part,
        }),
        (Value::Measure(a, unit), Value::Measure(b, other)) if unit == other => {
            Value::Measure(short_way(*a, *b, 360.0, part), *unit)
        }
        (Value::Vector(a), Value::Vector(b)) if a.len() == b.len() => {
            Value::Vector(a.iter().zip(b).map(|(a, b)| a + (b - a) * share).collect())
        }
        _ => if share < 0.5 { from } else { to }.clone(),
    }
}

/// From `a` toward `b` on a circle that is `round` long.
fn short_way(a: f64, b: f64, round: f64, share: f64) -> f64 {
    let way = (b - a + round * 0.5).rem_euclid(round) - round * 0.5;
    a + way * share
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hidl::Unit;

    fn number(value: Value) -> f64 {
        match value {
            Value::Number(number) | Value::Measure(number, _) => number,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_preset_that_builds_on_another_changes_only_what_it_says() {
        let fog = |density, height| Value::Object(vec![("density".into(), Value::Number(density)), ("height".into(), Value::Number(height))]);
        let base = FieldSet3D::new(&[("fog".into(), fog(0.02, 4.0)), ("time_of_day".into(), Value::Number(7.0))]);
        let one = [("fog".to_owned(), Value::Object(vec![("density".into(), Value::Number(0.2))]))];
        let own = FieldSet3D::new(&one).on(&base);
        assert_eq!(own.get("fog.density"), Some(&Value::Number(0.2)));
        assert_eq!(own.get("fog.height"), Some(&Value::Number(4.0)));
        assert_eq!(own.get("time_of_day"), Some(&Value::Number(7.0)));
        assert_eq!((own.fields.len(), own.get("fog.color")), (3, None));
    }

    #[test]
    fn a_preset_is_read_with_what_it_builds_on() {
        let files = [
            ("a/storm.environment.hor", "environment Storm: environments.rain { weather: { rain: 0.9 }, wind: { direction: 90deg } }"),
            ("a/rain.environment.hor", "environment Rain { weather: { rain: 0.4, clouds: 1 }, time_of_day: 15 }"),
            ("a/round.environment.hor", "environment Round: environments.round { }"),
            ("a/lost.environment.hor", "environment Lost: environments.sun { }"),
            ("a/wrong.environment.hor", "environment Wrong {\n    fog: { density },\n}"),
            ("a/scene.environment.hor", "environment Wrong { quality: high }"),
        ];
        let load = |name: &str| {
            let file = |path: &str| files.iter().find(|file| file.0 == path).map(|file| file.1.to_owned()).ok_or_else(|| format!("no {path}"));
            let named = |name: &str| Some(format!("a/{name}.environment.hor")).filter(|path| files.iter().any(|file| file.0 == path));
            FieldSet3D::load(PresetKind::Environment, &format!("a/{name}.environment.hor"), file, named)
        };
        let storm = load("storm").unwrap();
        assert_eq!(storm.get("weather.rain"), Some(&Value::Number(0.9)));
        assert_eq!(storm.get("weather.clouds"), Some(&Value::Number(1.0)));
        assert_eq!(storm.get("wind.direction"), Some(&Value::Measure(90.0, Unit::Degrees)));
        assert_eq!((storm.get("time_of_day"), storm.fields.len()), (Some(&Value::Number(15.0)), 4));
        let says = |name: &str| load(name).unwrap_err();
        assert!(says("round").contains("builds on itself"), "{}", says("round"));
        assert!(says("lost").contains("`environments.sun`"), "{}", says("lost"));
        assert!(says("wrong").starts_with("a/wrong.environment.hor:2:"), "{}", says("wrong"));
        assert!(says("scene").contains("`quality`"), "{}", says("scene"));
        assert_eq!(says("none"), "no a/none.environment.hor");
    }

    #[test]
    fn each_kind_of_value_has_its_way() {
        let half = |field: &str, a: f64, b: f64| number(between(field, &Value::Number(a), &Value::Number(b), 0.5));
        assert_eq!(half("fog.density", 0.1, 0.3), 0.2);
        // From eleven in the evening to three in the morning it goes past midnight, not back through the day.
        assert_eq!(half("time_of_day", 23.0, 3.0), 1.0);
        assert_eq!(half("time_of_day", 6.0, 18.5), 0.25);
        let warm = half("grading.white_temperature", 3_000.0, 9_000.0);
        assert!((warm - 4_500.0).abs() < 1.0, "{warm}");
        let angle = |a, b, share| number(between("wind.direction", &Value::Measure(a, Unit::Degrees), &Value::Measure(b, Unit::Degrees), share));
        assert_eq!(angle(350.0, 20.0, 0.5).rem_euclid(360.0), 5.0);
        let color = between("fog.color", &Value::Vector(vec![0.0, 0.5, 1.0, 1.0]), &Value::Vector(vec![1.0, 0.5, 0.0, 1.0]), 0.25);
        assert_eq!(color, Value::Vector(vec![0.25, 0.5, 0.75, 1.0]));
        let (aces, agx) = (Value::String("aces".into()), Value::String("agx".into()));
        assert_eq!(between("grading.tonemap", &aces, &agx, 0.49), aces);
        assert_eq!(between("grading.tonemap", &aces, &agx, 0.5), agx);
        assert_eq!(half("day_length", 600.0, 0.0), 0.0);
        assert_eq!(between("day_length", &Value::Number(600.0), &Value::Number(0.0), 0.4), Value::Number(600.0));
        // Both ends are the values themselves.
        assert_eq!(between("fog.density", &Value::Number(0.1), &Value::Number(0.3), 1.0), Value::Number(0.3));
        assert_eq!((eased(0.0), eased(0.5), eased(1.0), eased(7.0)), (0.0, 0.5, 1.0, 1.0));
    }
}

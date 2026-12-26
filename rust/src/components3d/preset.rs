//! Presets of the environment: some fields of an [`Environment3D`](super::Environment3D) with their values, which a scene can go
//! over to. Fields have the names of the registry, `fog.density`, so one rule per kind of value is enough for all of them.

use crate::hidl::Value;
use crate::render3d::mix_kelvin;

/// What a preset sets. All else stays as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvironmentPreset3D {
    pub fields: Vec<(String, Value)>,
}

impl EnvironmentPreset3D {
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
/// file, changes over in the middle.
pub fn between(field: &str, from: &Value, to: &Value, share: f32) -> Value {
    if share <= 0.0 {
        return from.clone();
    }
    if share >= 1.0 {
        return to.clone();
    }
    let part = f64::from(share);
    match (from, to) {
        (Value::Number(a), Value::Number(b)) => Value::Number(match field {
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
        let base = EnvironmentPreset3D::new(&[("fog".into(), fog(0.02, 4.0)), ("time_of_day".into(), Value::Number(7.0))]);
        let one = [("fog".to_owned(), Value::Object(vec![("density".into(), Value::Number(0.2))]))];
        let own = EnvironmentPreset3D::new(&one).on(&base);
        assert_eq!(own.get("fog.density"), Some(&Value::Number(0.2)));
        assert_eq!(own.get("fog.height"), Some(&Value::Number(4.0)));
        assert_eq!(own.get("time_of_day"), Some(&Value::Number(7.0)));
        assert_eq!((own.fields.len(), own.get("fog.color")), (3, None));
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
        // Both ends are the values themselves.
        assert_eq!(between("fog.density", &Value::Number(0.1), &Value::Number(0.3), 1.0), Value::Number(0.3));
        assert_eq!((eased(0.0), eased(0.5), eased(1.0), eased(7.0)), (0.0, 0.5, 1.0, 1.0));
    }
}

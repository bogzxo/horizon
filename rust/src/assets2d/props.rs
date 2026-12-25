//! Typed reading and writing of component properties: the HIDL `Value` a scene authors and the
//! Rust field it lands in, with the same leniency as the C# `HidlTypeRegistry.Properties`
//! (numbers round to the nearest whole number, enum names ignore case, a colour may leave its
//! alpha out).

use glam::{Vec2, Vec3};
use horizon_core::Color;
use horizon_hidl::{Unit, Value};

/// What a property holds, for tools that list or edit a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertyKind {
    Float,
    /// Written with its unit, as in `90deg`. The value of a property is in degrees.
    Angle,
    Int,
    /// The two of them with `null` for a number that the engine works out itself.
    MaybeFloat,
    MaybeInt,
    Bool,
    Text,
    Vec2,
    Vec3,
    Vec4,
    /// A rotation as `(pitch, yaw, roll)` in degrees.
    Euler,
    Array,
    Color,
    /// The path of a file in the project.
    Asset,
    /// One of these names (written as the name, read by name or by index).
    Choice(&'static [&'static str]),
}

/// One property of a registered component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertyInfo {
    pub name: &'static str,
    pub kind: PropertyKind,
}

/// A float as the double that prints the way the float does (`0.1`, not `0.10000000149011612`).
pub(crate) fn shortest(n: f32) -> f64 {
    format!("{n}").parse().unwrap_or_else(|_| f64::from(n))
}

pub(crate) fn number_value(n: f32) -> Value {
    Value::Number(shortest(n))
}

/// The degrees a component keeps in radians, `60` and not `60.000004` if that is what was set.
pub(crate) fn degrees_of(radians: f32) -> f32 {
    let degrees = radians.to_degrees();
    let tidy = (degrees * 1000.0).round() / 1000.0;
    if tidy.to_radians() == radians { tidy } else { degrees }
}

pub(crate) fn angle_value(degrees: f32) -> Value {
    Value::Measure(shortest(degrees), Unit::Degrees)
}

pub(crate) fn vec2_value(v: Vec2) -> Value {
    Value::Vector(vec![v.x, v.y])
}

pub(crate) fn vec3_value(v: Vec3) -> Value {
    Value::Vector(v.to_array().to_vec())
}

pub(crate) fn color_value(c: Color) -> Value {
    Value::Vector(vec![c.r, c.g, c.b, c.a])
}

pub(crate) fn read_float(value: &Value) -> Result<f32, String> {
    let n = read_number(value)? as f32;
    if n.is_finite() {
        Ok(n)
    } else {
        Err("the number does not fit a float".to_owned())
    }
}

/// An angle in degrees.
pub(crate) fn read_angle(value: &Value) -> Result<f32, String> {
    match value {
        Value::Measure(n, Unit::Degrees) => read_float(&Value::Number(*n)),
        Value::Number(_) => {
            Err(format!("an angle is written with its unit, as {}deg", horizon_hidl::write_value(value)))
        }
        other => Err(format!("expected an angle such as 90deg, found {}", describe(other))),
    }
}

// Keep all 32 collision bits and signed layer indices through HIDL capture.
fn read_number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(n) if n.is_finite() => Ok(*n),
        Value::Number(_) => Err("the number is not finite".to_owned()),
        Value::Measure(n, unit) => {
            let n = horizon_hidl::write_value(&Value::Number(*n));
            Err(format!("this is a number without a unit, so {n} and not {n}{}", unit.ending()))
        }
        other => Err(format!("expected a number, found {}", describe(other))),
    }
}

pub(crate) fn read_int(value: &Value) -> Result<i32, String> {
    let n = read_number(value)?.round_ties_even();
    if n >= f64::from(i32::MIN) && n <= f64::from(i32::MAX) {
        Ok(n as i32)
    } else {
        Err("the number does not fit a whole number".to_owned())
    }
}

pub(crate) fn read_bool(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(*n != 0.0),
        other => Err(format!("expected true or false, found {}", describe(other))),
    }
}

pub(crate) fn read_text(value: &Value) -> Result<&str, String> {
    match value {
        Value::String(s) => Ok(s),
        other => Err(format!("expected text, found {}", describe(other))),
    }
}

fn floats(value: &Value) -> Result<Vec<f32>, String> {
    match value {
        Value::Vector(v) => Ok(v.clone()),
        Value::Array(items) => items.iter().map(read_float).collect(),
        other => Err(format!(
            "expected a vector like (1, 2), found {}",
            describe(other)
        )),
    }
}

pub(crate) fn read_vec2(value: &Value) -> Result<Vec2, String> {
    match floats(value)?.as_slice() {
        [x, y, ..] => Ok(Vec2::new(*x, *y)),
        _ => Err("a vector here needs two numbers".to_owned()),
    }
}

/// Unlike the others it takes no extra numbers: there are no older files that have them.
pub(crate) fn read_vec3(value: &Value) -> Result<Vec3, String> {
    match floats(value)?.as_slice() {
        &[x, y, z] => Ok(Vec3::new(x, y, z)),
        other => Err(format!("expected three numbers like (1, 2, 3), found {}", other.len())),
    }
}

pub(crate) fn read_vec4(value: &Value) -> Result<[f32; 4], String> {
    match floats(value)?.as_slice() {
        [a, b, c, d, ..] => Ok([*a, *b, *c, *d]),
        _ => Err("a vector here needs four numbers".to_owned()),
    }
}

pub(crate) fn read_uint(value: &Value) -> Result<u32, String> {
    let n = read_number(value)?.round_ties_even();
    if (0.0..=f64::from(u32::MAX)).contains(&n) {
        Ok(n as u32)
    } else {
        Err("the number is not a whole number from 0 to 4294967295".to_owned())
    }
}

pub(crate) fn read_color(value: &Value) -> Result<Color, String> {
    if let Value::Number(value) = value {
        if !(0.0..=16_777_215.0).contains(value) || value.fract() != 0.0 {
            return Err("an RGB color must be a whole number from 0x000000 through 0xffffff".into());
        }
        let rgb = *value as u32;
        return Ok(Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
    }
    match floats(value)?.as_slice() {
        [r, g, b] => Ok(Color::rgba(*r, *g, *b, 1.0)),
        [r, g, b, a, ..] => Ok(Color::rgba(*r, *g, *b, *a)),
        _ => Err("a colour needs three or four numbers".to_owned()),
    }
}

/// The index of the name `value` stands for.
pub(crate) fn read_choice(value: &Value, names: &[&str]) -> Result<usize, String> {
    match value {
        Value::String(name) => names
            .iter()
            .position(|n| n == name)
            .ok_or_else(|| format!("'{name}' is not one of {}", names.join(", "))),
        other => Err(format!(
            "expected one of {}, found {}",
            names.join(", "),
            describe(other)
        )),
    }
}

pub(crate) fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        Value::Vector(_) => "a vector",
        Value::Measure(..) => "a number with a unit",
        _ => "a value",
    }
}

pub(crate) fn find<'a>(props: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
    props
        .iter()
        .find(|(k, _)| super::registry::property_name_eq(k, name))
        .map(|(_, v)| v)
}

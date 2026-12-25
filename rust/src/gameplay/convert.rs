//! Values crossing between a document (`horizon_hidl::Value`) and the script heap.

use std::rc::Rc;

use hidl_runtime::{Heap, Trap, Value as Vm};
use horizon_hidl::{Unit, Value as Doc, write_value};

use crate::assets2d::props;

const MAX_DEPTH: usize = 8;

/// A document value as the script heap holds it. `ty` is the declared type of the parameter or
/// field it is for (`f32`, `int`, `px`, ...); without one a number stays an integer when it is
/// whole and a double otherwise.
pub(crate) fn to_vm(heap: &mut Heap, value: &Doc, ty: Option<&str>) -> Result<Vm, Trap> {
    to_vm_at(heap, value, ty, 0)
}

fn to_vm_at(heap: &mut Heap, value: &Doc, ty: Option<&str>, depth: usize) -> Result<Vm, Trap> {
    if depth > MAX_DEPTH {
        return Err(Trap::OutOfBounds);
    }
    let ty = ty.map(|t| t.trim().trim_end_matches('?'));
    Ok(match value {
        Doc::Null => Vm::Null,
        Doc::Bool(b) => Vm::Bool(*b),
        Doc::Number(_) if matches!(ty, Some("vec3" | "vec4")) => color(value, ty)?,
        Doc::Vector(v) if matches!((ty, v.len()), (Some("vec3"), 4) | (Some("vec4"), 3)) => color(value, ty)?,
        Doc::Number(n) => number(*n, ty),
        Doc::Measure(n, unit) => match unit {
            // A `duration` is held in milliseconds, whatever it was written in.
            Unit::Seconds if matches!(ty, Some("duration" | "ms")) => Vm::Milliseconds(n * 1000.0),
            Unit::Milliseconds if ty == Some("s") => Vm::Seconds(n / 1000.0),
            Unit::Degrees => Vm::Degrees(*n),
            Unit::Seconds => Vm::Seconds(*n),
            Unit::Milliseconds => Vm::Milliseconds(*n),
            Unit::Pixels => Vm::Px(*n),
            Unit::Points => Vm::Pt(*n),
            Unit::Ems => Vm::Em(*n),
            Unit::Percent => Vm::Percent(*n),
            Unit::Frames => Vm::Frames(n.round_ties_even() as i64),
        },
        Doc::String(s) => Vm::Text(s.as_str().into()),
        Doc::Vector(v) => match v.as_slice() {
            [x, y] => Vm::Vec2([*x, *y]),
            [x, y, z] => Vm::Vec3([*x, *y, *z]),
            [x, y, z, w] => Vm::Vec4(Rc::new([*x, *y, *z, *w])),
            _ => return Err(Trap::OutOfBounds),
        },
        Doc::Array(items) => {
            let mut converted = Vec::with_capacity(items.len());
            for item in items {
                converted.push(to_vm_at(heap, item, None, depth + 1)?);
            }
            Vm::List(heap.list_from(converted)?)
        }
        Doc::Object(fields) => {
            let object = heap.alloc_object()?;
            for (name, field) in fields {
                let field = to_vm_at(heap, field, None, depth + 1)?;
                heap.set_field(object, name, field)?;
            }
            Vm::Object(object)
        }
        Doc::Function(_) => return Err(Trap::ExpectedReference),
    })
}

/// A `@color` parameter, which a document may write as `0xffb46b`, with an alpha or without.
fn color(value: &Doc, ty: Option<&str>) -> Result<Vm, Trap> {
    let color = props::read_color(value).map_err(|_| Trap::OutOfBounds)?;
    Ok(match ty {
        Some("vec3") => Vm::Vec3([color.r, color.g, color.b]),
        _ => Vm::Vec4(Rc::new([color.r, color.g, color.b, color.a])),
    })
}

/// The color that a script writes as `0xrrggbb`.
pub(crate) fn color_of(hex: i64) -> horizon_core::Color {
    props::read_color(&Doc::Number(hex as f64)).unwrap_or(horizon_core::Color::WHITE)
}

/// Whether a field of type `ty` can be this value, as far as units go: `90deg` for an angle, and no `90`.
pub(crate) fn has_unit_of(value: &Doc, ty: Option<&str>) -> Result<(), String> {
    use Unit::*;
    let Some(ty) = ty.map(|ty| ty.trim().trim_end_matches('?')) else { return Ok(()) };
    let (what, units): (_, &[Unit]) = match ty {
        "angle" | "deg" => ("an angle", &[Degrees]),
        "duration" | "ms" | "s" => ("a duration", &[Seconds, Milliseconds]),
        "frames" | "fr" => ("a number of frames", &[Frames]),
        "length" => ("a length", &[Pixels, Points, Ems, Percent]),
        "float" | "f32" | "f64" | "number" | "int" | "i64" | "u8" | "byte" => ("a number", &[]),
        _ => return Ok(()),
    };
    match value {
        Doc::Measure(_, unit) if units.contains(unit) => Ok(()),
        Doc::Number(_) if matches!(ty, "length") || units.is_empty() => Ok(()),
        Doc::Number(_) => Err(format!("this is {what}, so write {}{}", write_value(value), units[0].ending())),
        Doc::Measure(..) | Doc::String(_) | Doc::Bool(_) | Doc::Vector(_) => {
            Err(format!("this is {what}, and {} is not", write_value(value)))
        }
        _ => Ok(()),
    }
}

fn number(n: f64, ty: Option<&str>) -> Vm {
    match ty {
        Some("f32") => Vm::F32(n as f32),
        Some("f64" | "float" | "double") => Vm::F64(n),
        Some("int" | "i64" | "i32") => Vm::Int(n.round_ties_even() as i64),
        // As in a script, where `length` takes a plain number too.
        Some("px" | "length") => Vm::Px(n),
        _ if n.fract() == 0.0 && n.abs() < 9.0e15 => Vm::Int(n as i64),
        _ => Vm::F64(n),
    }
}

/// A script value as a document value. Handles that no longer resolve, closures and awaitables
/// come out as `Null`.
pub(crate) fn from_vm(heap: &Heap, value: &Vm) -> Doc {
    from_vm_at(heap, value, &mut vec![])
}

/// `inside` are the objects around the value. A component knows its entity, and nobody wants that one all over again.
fn from_vm_at(heap: &Heap, value: &Vm, inside: &mut Vec<Option<(u64, u32)>>) -> Doc {
    let object = match value {
        Vm::Object(h) => Some(h.to_bits()),
        Vm::List(_) | Vm::Tuple(_) | Vm::Map(_) => None,
        _ => return from_vm_inside(heap, value, inside),
    };
    if inside.len() > MAX_DEPTH || object.is_some() && inside.contains(&object) {
        return Doc::Null;
    }
    inside.push(object);
    let doc = from_vm_inside(heap, value, inside);
    inside.pop();
    doc
}

fn from_vm_inside(heap: &Heap, value: &Vm, inside: &mut Vec<Option<(u64, u32)>>) -> Doc {
    match value {
        Vm::Bool(b) => Doc::Bool(*b),
        Vm::Int(n) => Doc::Number(*n as f64),
        Vm::F32(n) => Doc::Number(shortest(*n)),
        Vm::F64(n) => Doc::Number(*n),
        Vm::Px(n) => Doc::Measure(*n, Unit::Pixels),
        Vm::Pt(n) => Doc::Measure(*n, Unit::Points),
        Vm::Em(n) => Doc::Measure(*n, Unit::Ems),
        Vm::Percent(n) => Doc::Measure(*n, Unit::Percent),
        Vm::Degrees(n) => Doc::Measure(*n, Unit::Degrees),
        Vm::Milliseconds(n) => Doc::Measure(*n, Unit::Milliseconds),
        Vm::Seconds(n) => Doc::Measure(*n, Unit::Seconds),
        Vm::Frames(n) => Doc::Measure(*n as f64, Unit::Frames),
        Vm::Text(t) | Vm::Motion(t) => Doc::String(t.as_str().to_owned()),
        Vm::Vec2(v) => Doc::Vector(v.to_vec()),
        Vm::Vec3(v) => Doc::Vector(v.to_vec()),
        Vm::Vec4(v) => Doc::Vector(v.to_vec()),
        Vm::List(h) | Vm::Tuple(h) => Doc::Array(
            heap.list(*h)
                .map(|items| items.iter().map(|v| from_vm_at(heap, v, inside)).collect())
                .unwrap_or_default(),
        ),
        Vm::Object(h) => Doc::Object(
            heap.object(*h)
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(k, v)| (k.as_str().to_owned(), from_vm_at(heap, v, inside)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Vm::Map(h) => Doc::Object(
            heap.map(*h)
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(k, v)| (k.as_str().to_owned(), from_vm_at(heap, v, inside)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => Doc::Null,
    }
}

/// A float as the double that prints the way the float does.
pub(crate) fn shortest(n: f32) -> f64 {
    format!("{n}").parse().unwrap_or_else(|_| f64::from(n))
}

/// The number a script value stands for, when it is one.
pub(crate) fn as_f64(value: &Vm) -> Option<f64> {
    Some(match value {
        Vm::Int(n) => *n as f64,
        Vm::F32(n) => f64::from(*n),
        Vm::F64(n) | Vm::Px(n) | Vm::Pt(n) | Vm::Em(n) | Vm::Percent(n) | Vm::Degrees(n)
        | Vm::Milliseconds(n) | Vm::Seconds(n) => *n,
        Vm::Frames(n) => *n as f64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_is_a_vector_to_a_script() {
        let mut heap = Heap::with_limit(1 << 20).unwrap();
        let mut read = |value: Doc, ty: &str| to_vm(&mut heap, &value, Some(ty)).unwrap();
        assert_eq!(read(Doc::Number(f64::from(0xff0000)), "vec3"), Vm::Vec3([1.0, 0.0, 0.0]));
        assert_eq!(read(Doc::Number(f64::from(0x00ff00)), "vec4"), Vm::Vec4([0.0, 1.0, 0.0, 1.0].into()));
        assert_eq!(read(Doc::Vector(vec![0.5, 0.25, 1.0]), "vec4?"), Vm::Vec4([0.5, 0.25, 1.0, 1.0].into()));
        assert_eq!(read(Doc::Vector(vec![0.5, 0.25, 1.0, 0.5]), "vec3"), Vm::Vec3([0.5, 0.25, 1.0]));
        // Everything else is as it was written.
        assert_eq!(read(Doc::Vector(vec![0.5, 0.25]), "vec2"), Vm::Vec2([0.5, 0.25]));
        assert_eq!(read(Doc::Number(3.0), "f32"), Vm::F32(3.0));
    }
}

//! Values crossing between a document (`horizon_hidl::Value`) and the script heap.

use std::rc::Rc;

use hidl_runtime::{Heap, Trap, Value as Vm};
use horizon_hidl::Value as Doc;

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
        Doc::Number(n) => number(*n, ty),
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

fn number(n: f64, ty: Option<&str>) -> Vm {
    match ty {
        Some("f32") => Vm::F32(n as f32),
        Some("f64" | "float" | "double") => Vm::F64(n),
        Some("int" | "i64" | "i32") => Vm::Int(n.round_ties_even() as i64),
        Some("px") => Vm::Px(n),
        Some("pt") => Vm::Pt(n),
        Some("em") => Vm::Em(n),
        Some("%" | "percent") => Vm::Percent(n),
        Some("deg" | "degrees") => Vm::Degrees(n),
        Some("ms") => Vm::Milliseconds(n),
        Some("s" | "seconds") => Vm::Seconds(n),
        Some("fr" | "frames") => Vm::Frames(n.round_ties_even() as i64),
        _ if n.fract() == 0.0 && n.abs() < 9.0e15 => Vm::Int(n as i64),
        _ => Vm::F64(n),
    }
}

/// A script value as a document value. Handles that no longer resolve, closures and awaitables
/// come out as `Null`.
pub(crate) fn from_vm(heap: &Heap, value: &Vm) -> Doc {
    from_vm_at(heap, value, 0)
}

fn from_vm_at(heap: &Heap, value: &Vm, depth: usize) -> Doc {
    if depth > MAX_DEPTH {
        return Doc::Null;
    }
    match value {
        Vm::Bool(b) => Doc::Bool(*b),
        Vm::Int(n) => Doc::Number(*n as f64),
        Vm::F32(n) => Doc::Number(shortest(*n)),
        Vm::F64(n) | Vm::Px(n) | Vm::Pt(n) | Vm::Em(n) | Vm::Percent(n) | Vm::Degrees(n)
        | Vm::Milliseconds(n) | Vm::Seconds(n) => Doc::Number(*n),
        Vm::Frames(n) => Doc::Number(*n as f64),
        Vm::Text(t) | Vm::Motion(t) => Doc::String(t.as_str().to_owned()),
        Vm::Vec2(v) => Doc::Vector(v.to_vec()),
        Vm::Vec3(v) => Doc::Vector(v.to_vec()),
        Vm::Vec4(v) => Doc::Vector(v.to_vec()),
        Vm::List(h) | Vm::Tuple(h) => Doc::Array(
            heap.list(*h)
                .map(|items| items.iter().map(|v| from_vm_at(heap, v, depth + 1)).collect())
                .unwrap_or_default(),
        ),
        Vm::Object(h) => Doc::Object(
            heap.object(*h)
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(k, v)| (k.as_str().to_owned(), from_vm_at(heap, v, depth + 1)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Vm::Map(h) => Doc::Object(
            heap.map(*h)
                .map(|fields| {
                    fields
                        .iter()
                        .map(|(k, v)| (k.as_str().to_owned(), from_vm_at(heap, v, depth + 1)))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => Doc::Null,
    }
}

/// A float as the double that prints the way the float does.
fn shortest(n: f32) -> f64 {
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

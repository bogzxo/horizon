//! The `math` module. Most of it takes a number or a vector (each component on its own).

use std::rc::Rc;

use super::Args;
use crate::{interp::Interp, value::*};

const FUNCTIONS: &[&str] = &[
    "math.abs",
    "math.floor",
    "math.ceil",
    "math.sqrt",
    "math.sign",
    "math.sin",
    "math.cos",
    "math.tan",
    "math.asin",
    "math.acos",
    "math.atan",
    "math.exp",
    "math.log",
    "math.to_radians",
    "math.to_degrees",
    "math.round",
    "math.atan2",
    "math.pow",
    "math.min",
    "math.max",
    "math.clamp",
    "math.lerp",
    "math.distance",
    "math.length",
    "math.normalize",
    "math.dot",
    "math.random",
    "math.chance",
    "math.pick",
];

pub(super) fn module() -> V {
    let mut map = Map::new();
    map.insert("pi", V::Num(std::f64::consts::PI));
    map.insert("tau", V::Num(std::f64::consts::TAU));
    map.insert("e", V::Num(std::f64::consts::E));
    for name in FUNCTIONS {
        map.insert(
            &name[5..],
            V::Builtin(Rc::new(Builtin {
                name: *name,
                recv: None,
            })),
        );
    }
    V::obj(map)
}

/// A function on a number, or on each component of a vector.
fn each(args: &Args, name: &str, f: impl Fn(f64) -> f64) -> Res<V> {
    match args.get(0) {
        V::Num(n) => Ok(V::Num(f(n))),
        V::Vec(v) => Ok(V::Vec(v.map(|x| f(f64::from(x)) as f32))),
        other => Err(args.wrong(format!(
            "math.{name} takes a number or a vector, not {}.",
            type_name(&other)
        ))),
    }
}

/// A function on two numbers, or on the components of two vectors of the same size.
fn combine(name: &str, a: &V, b: &V, f: impl Fn(f64, f64) -> f64) -> Res<V> {
    match (a, b) {
        (V::Num(x), V::Num(y)) => Ok(V::Num(f(*x, *y))),
        (V::Vec(x), V::Vec(y)) if x.n == y.n => {
            let mut out = *x;
            for i in 0..x.n {
                out.c[i] = f(f64::from(x.c[i]), f64::from(y.c[i])) as f32;
            }
            Ok(V::Vec(out))
        }
        _ => fail(format!(
            "math.{name} takes two numbers or two vectors of the same size."
        )),
    }
}

fn fold(args: &Args, name: &str, f: impl Fn(f64, f64) -> f64 + Copy) -> Res<V> {
    if args.len() == 0 {
        return Err(args.wrong("give it something to compare."));
    }
    // A single list is folded over its items
    let items: Vec<V> = match (args.len(), args.get(0)) {
        (1, V::List(list)) => list.borrow().0.clone(),
        _ => args.values.to_vec(),
    };
    let Some((first, rest)) = items.split_first() else {
        return Ok(V::Null);
    };
    let mut result = first.clone();
    for next in rest {
        result = combine(name, &result, next, f)?;
    }
    Ok(result)
}

fn lengths(v: VecN) -> f64 {
    f64::from(v.as_slice().iter().map(|x| x * x).sum::<f32>().sqrt())
}

pub(super) fn call(it: &mut Interp, name: &str, args: &Args) -> Res<V> {
    match name {
        "abs" => each(args, name, f64::abs),
        "floor" => each(args, name, f64::floor),
        "ceil" => each(args, name, f64::ceil),
        "sqrt" => each(args, name, f64::sqrt),
        "sign" => each(args, name, |x| {
            if x > 0.0 {
                1.0
            } else if x < 0.0 {
                -1.0
            } else {
                0.0
            }
        }),
        "sin" => each(args, name, f64::sin),
        "cos" => each(args, name, f64::cos),
        "tan" => each(args, name, f64::tan),
        "asin" => each(args, name, f64::asin),
        "acos" => each(args, name, f64::acos),
        "atan" => each(args, name, f64::atan),
        "exp" => each(args, name, f64::exp),
        "log" => each(args, name, f64::ln),
        "to_radians" => each(args, name, f64::to_radians),
        "to_degrees" => each(args, name, f64::to_degrees),
        // To whole numbers (halves away from zero), or to so many digits after the point
        "round" => {
            let scale = 10f64.powi(args.integer_or(1, 0)?.clamp(-15, 15) as i32);
            each(args, name, |x| (x * scale).round() / scale)
        }
        "atan2" => Ok(V::Num(args.number(0)?.atan2(args.number(1)?))),
        "pow" => Ok(V::Num(args.number(0)?.powf(args.number(1)?))),
        "min" => fold(args, name, f64::min),
        "max" => fold(args, name, f64::max),
        "clamp" => {
            let (low, high) = (args.number(1)?, args.number(2)?);
            each(args, name, |x| x.max(low).min(high))
        }
        "lerp" => {
            let t = args.number(2)?;
            combine(name, &args.get(0), &args.get(1), |a, b| a + (b - a) * t)
        }
        "distance" => {
            let (a, b) = (args.vector(0)?, args.vector(1)?);
            if a.n != b.n {
                return Err(args.wrong("the two vectors have to be the same size."));
            }
            let mut difference = a;
            for i in 0..a.n {
                difference.c[i] = a.c[i] - b.c[i];
            }
            Ok(V::Num(lengths(difference)))
        }
        "length" => Ok(V::Num(lengths(args.vector(0)?))),
        "normalize" => {
            let v = args.vector(0)?;
            let length = lengths(v) as f32;
            // Nothing points nowhere
            Ok(V::Vec(if length > 0.0 {
                v.map(|x| x / length)
            } else {
                v
            }))
        }
        "dot" => {
            let (a, b) = (args.vector(0)?, args.vector(1)?);
            if a.n != b.n {
                return Err(args.wrong("the two vectors have to be the same size."));
            }
            Ok(V::Num(f64::from(
                a.as_slice()
                    .iter()
                    .zip(b.as_slice())
                    .map(|(x, y)| x * y)
                    .sum::<f32>(),
            )))
        }
        // random() is 0 up to 1, random(n) is 0 up to n, random(a, b) is a up to b. Whole numbers if both ends are whole
        "random" => {
            if !args.has(0) {
                return Ok(V::Num(it.core.random()));
            }
            let (low, high) = if args.has(1) {
                (args.number(0)?, args.number(1)?)
            } else {
                (0.0, args.number(0)?)
            };
            let whole = low == low.floor() && high == high.floor();
            let roll = it.core.random();
            Ok(V::Num(if whole {
                if high <= low {
                    low
                } else {
                    low + (roll * (high - low)).floor()
                }
            } else {
                low + roll * (high - low)
            }))
        }
        "chance" => Ok(V::Bool(it.core.random() < args.number(0)?)),
        // One item out of a list, or one out of the arguments
        "pick" => {
            let items: Vec<V> = match (args.len(), args.get(0)) {
                (1, V::List(list)) => list.borrow().0.clone(),
                _ => args.values.to_vec(),
            };
            if items.is_empty() {
                return Ok(V::Null);
            }
            let at = ((it.core.random() * items.len() as f64) as usize).min(items.len() - 1);
            Ok(items[at].clone())
        }
        other => Err(args.wrong(format!("there is no function '{other}'."))),
    }
}

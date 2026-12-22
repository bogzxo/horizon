//! The global functions: `print text number format typeof len keys values entries has range merge include defined
//! definition error to_text reset`.

use super::Args;
use crate::{interp::Interp, value::*, writer};

pub(crate) const GLOBALS: [&str; 18] = [
    "print",
    "text",
    "number",
    "format",
    "typeof",
    "len",
    "keys",
    "values",
    "entries",
    "has",
    "range",
    "merge",
    "include",
    "defined",
    "definition",
    "error",
    "to_text",
    "reset",
];

pub(super) fn call(it: &mut Interp, name: &str, args: &Args) -> Res<V> {
    match name {
        "print" => {
            let line = args
                .values
                .iter()
                .map(text_of)
                .collect::<Vec<_>>()
                .join(" ");
            if let Some(output) = it.core.output.as_mut() {
                output(&line);
            }
            Ok(V::text(line))
        }
        "text" => {
            // Everything handed over, joined. text(a, " ", b) is a cheap way to build a line
            Ok(V::text(args.values.iter().map(text_of).collect::<String>()))
        }
        "number" => Ok(match args.get(0) {
            V::Num(n) => V::Num(n),
            V::Bool(b) => V::Num(if b { 1.0 } else { 0.0 }),
            V::Str(text) if text.trim().parse::<f64>().is_ok() => {
                V::Num(text.trim().parse().unwrap_or(0.0))
            }
            // What can't be read as a number comes back as whatever the caller said, null if they said nothing
            _ => args.get(1),
        }),
        "format" => {
            // format("{0} of {1}", a, b), or format("{name} has {health}", object), what is in the braces filled in
            if let V::Str(pattern) = args.get(0) {
                return Ok(V::text(fill(&pattern, args)));
            }
            // A number with so many digits after the point, for a HUD that shouldn't jitter
            let digits = args.integer_or(1, 2)?.clamp(0, 9) as usize;
            Ok(V::text(format!("{:.digits$}", args.number(0)?)))
        }
        "typeof" => Ok(V::text(type_label(&args.get(0)))),
        "len" => match args.get(0) {
            V::List(items) => Ok(V::Num(items.borrow().len() as f64)),
            V::Str(text) => Ok(V::Num(text.chars().count() as f64)),
            V::Obj(map) => Ok(V::Num(map.borrow().len() as f64)),
            other => Err(args.wrong(format!("a {} has no length.", type_name(&other)))),
        },
        "keys" => Ok(V::list(
            args.object(0)?.borrow().keys().map(V::text).collect(),
        )),
        "values" => {
            let held: Vec<V> = args
                .object(0)?
                .borrow()
                .iter()
                .map(|(_, v)| v.clone())
                .collect();
            let mut out = Vec::with_capacity(held.len());
            for v in held {
                out.push(live(v, &it.core.user)?);
            }
            Ok(V::list(out))
        }
        // entries(object) is a list of [key, value], one a key, for handing the pairs on somewhere
        "entries" => {
            let held: Vec<(String, V)> = args
                .object(0)?
                .borrow()
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect();
            let mut out = Vec::with_capacity(held.len());
            for (k, v) in held {
                out.push(V::list(vec![V::text(k), live(v, &it.core.user)?]));
            }
            Ok(V::list(out))
        }
        "has" => match args.get(0) {
            V::Obj(map) => Ok(V::Bool(map.borrow().contains_key(args.text(1)?))),
            V::List(items) => {
                let wanted = args.get(1);
                Ok(V::Bool(
                    items.borrow().iter().any(|item| equal(item, &wanted)),
                ))
            }
            V::Str(text) => Ok(V::Bool(text.contains(args.text(1)?))),
            host @ V::Host(_) => Ok(V::Bool(crate::interp::contains(&host, &args.get(1))?)),
            other => Err(args.wrong(format!("a {} has nothing to look in.", type_name(&other)))),
        },
        // range(n) is 0 up to n, range(a, b) is a up to b, range(a, b, step) in steps
        "range" => {
            let (from, to) = if args.has(1) {
                (args.number(0)?, args.number(1)?)
            } else {
                (0.0, args.number(0)?)
            };
            let step = args.number_or(2, 1.0)?;
            if step == 0.0 || step.is_nan() {
                return Err(args.wrong("a step of 0 never gets anywhere."));
            }
            if (to - from) / step > 10_000_000.0 {
                return Err(args.wrong("that is too many numbers for one list."));
            }
            let mut out = Vec::new();
            let mut value = from;
            while if step > 0.0 { value < to } else { value > to } {
                out.push(V::Num(value));
                value += step;
            }
            Ok(V::list(out))
        }
        // merge(base, over, ...) is base with what over says on top, all the way down. An object in both is merged in
        // turn, anything else over has is what it is. Nothing given is changed
        "merge" => {
            let mut merged = args.get(0);
            for next in args.values.iter().skip(1) {
                merged = merge(&merged, next, 0);
            }
            Ok(merged)
        }
        "error" => Err(crate::Error::new(
            args.text_or(0, "The script said stop.")?.to_string(),
            0,
            0,
        )),
        "include" => it.include(args.text(0)?),
        // reset() forgets everything the program declared, the scope the next run starts from is empty
        "reset" => {
            it.core.reset_user();
            Ok(V::text("UserScope Reset!"))
        }
        "defined" => Ok(V::Bool(it.defines.contains_key(args.text(0)?))),
        "definition" => Ok(it.defines.get(args.text(0)?).map_or(V::Null, V::text)),
        // to_text(value) gives a value back as the source that declares it, to_text() the whole user scope
        "to_text" => {
            if args.len() > 0 {
                let public = it.core.export(&args.get(0));
                // The C# `HIDLWriter`, a short list on a line, `write_value` when it is nested too deep to write that way
                let written = crate::write_styled(&public, false)
                    .unwrap_or_else(|| writer::write_value(&public));
                return Ok(V::text(written));
            }
            Ok(V::text(it.core.user_text()))
        }
        other => Err(args.wrong(format!("there is no function '{other}'."))),
    }
}

/// `format("{0} of {1}", a, b)` and `format("{name} ...", object)`: what is in the braces filled in, a brace that
/// names nothing left as it is.
fn fill(pattern: &str, args: &Args) -> String {
    let named = match (args.len(), args.values.get(1)) {
        (2, Some(V::Obj(map))) => Some(map),
        _ => None,
    };
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = rest.find('}') else { break };
        let inside = &rest[1..close];
        let replacement = match inside.parse::<usize>() {
            Ok(index) if inside.bytes().all(|b| b.is_ascii_digit()) && index + 1 < args.len() => {
                Some(text_of(&args.values[index + 1]))
            }
            _ => named.and_then(|map| map.borrow().get(inside).map(text_of)),
        };
        match replacement {
            Some(text) => {
                out.push_str(&text);
                rest = &rest[close + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// How deep objects are merged into each other; below that the upper one wins whole, which also ends a cycle.
const MAX_MERGE_DEPTH: usize = 64;

fn merge(under: &V, over: &V, depth: usize) -> V {
    let (V::Obj(below), V::Obj(above)) = (under, over) else {
        return if matches!(over, V::Null) {
            under.clone()
        } else {
            over.clone()
        };
    };
    if depth >= MAX_MERGE_DEPTH {
        return over.clone();
    }
    let mut merged = below.borrow().0.clone();
    for (key, value) in above.borrow().iter() {
        let next = match merged.get(key) {
            Some(was) => merge(was, value, depth + 1),
            None => value.clone(),
        };
        merged.insert(key, next);
    }
    V::obj(merged)
}

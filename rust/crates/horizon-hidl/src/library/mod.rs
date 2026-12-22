//! The standard library: the global functions, `math`, and the members of texts and lists.
//!
//! Every function is a [`Builtin`] named by what it is (`print`, `math.sin`, `list.push`); a member read off a list or
//! a text without calling it is the same function bound to what it was read off.

mod globals;
mod list;
mod math;
mod text;

use std::rc::Rc;

use crate::{interp::Interp, suggest, value::*};

/// Declares the library in `env` (the scope under the program's own, so a program can shadow any of it).
pub(crate) fn install(env: &Env) {
    for name in globals::GLOBALS {
        let _ = declare(
            env,
            name,
            V::Builtin(Rc::new(Builtin { name, recv: None })),
            true,
        );
    }
    let _ = declare(env, "version", V::text(env!("CARGO_PKG_VERSION")), true);
    let _ = declare(env, "math", math::module(), true);
}

pub(crate) fn call_builtin(it: &mut Interp, builtin: &Builtin, args: &[V]) -> Res<V> {
    let args = Args {
        name: builtin.name,
        values: args,
    };
    match &builtin.recv {
        Some(V::List(list)) => list::call(it, list, builtin.name, &args),
        Some(V::Str(text)) => text::call(text, builtin.name, &args),
        Some(other) => fail(format!("{} has no '{}'.", type_name(other), builtin.name)),
        None => match builtin.name.strip_prefix("math.") {
            Some(name) => math::call(it, name, &args),
            None => globals::call(it, builtin.name, &args),
        },
    }
}

fn bind(target: &V, name: &'static str) -> V {
    V::Builtin(Rc::new(Builtin {
        name,
        recv: Some(target.clone()),
    }))
}

/// `list.push(x)` and `text.trim()` as they are called: the result, or `None` when the member is not a method.
pub(crate) fn try_method(it: &mut Interp, target: &V, name: &str, args: &[V]) -> Res<Option<V>> {
    let table = match target {
        V::List(_) => list::METHODS,
        V::Str(_) => text::METHODS,
        _ => return Ok(None),
    };
    let Some(name) = table.iter().find(|m| **m == name) else {
        return Ok(None);
    };
    let builtin = Builtin {
        name,
        recv: Some(target.clone()),
    };
    call_builtin(it, &builtin, args).map(Some)
}

/// `list.count`, `list.first`, or a method read without being called.
pub(crate) fn list_member(target: &V, name: &str) -> Res<V> {
    let V::List(items) = target else {
        return fail("Not a list.");
    };
    let items = items.borrow();
    match name {
        "count" | "length" => Ok(V::Num(items.len() as f64)),
        "first" => Ok(items.first().cloned().unwrap_or(V::Null)),
        "last" => Ok(items.last().cloned().unwrap_or(V::Null)),
        _ => match list::METHODS.iter().find(|m| **m == name) {
            Some(method) => Ok(bind(target, method)),
            None => {
                let everything: Vec<&str> = ["count", "length", "first", "last"]
                    .into_iter()
                    .chain(list::METHODS.iter().copied())
                    .collect();
                fail(format!(
                    "A list has no '{name}'.{} It has {}.",
                    suggest::nearest(name, everything.iter().copied()),
                    suggest::listed(&everything)
                ))
            }
        },
    }
}

/// `text.length`, or a method read without being called.
pub(crate) fn text_member(target: &V, name: &str) -> Res<V> {
    let V::Str(text) = target else {
        return fail("Not a text.");
    };
    match name {
        "length" | "count" => Ok(V::Num(text.chars().count() as f64)),
        _ => match text::METHODS.iter().find(|m| **m == name) {
            Some(method) => Ok(bind(target, method)),
            None => {
                let everything: Vec<&str> = ["length", "count"]
                    .into_iter()
                    .chain(text::METHODS.iter().copied())
                    .collect();
                fail(format!(
                    "A text has no '{name}'.{} It has {}.",
                    suggest::nearest(name, everything.iter().copied()),
                    suggest::listed(&everything)
                ))
            }
        },
    }
}

/// What a library function was handed, with the checks every one of them needs.
pub(crate) struct Args<'a> {
    pub name: &'a str,
    pub values: &'a [V],
}

impl Args<'_> {
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Argument `i`, null when it isn't there.
    pub fn get(&self, i: usize) -> V {
        self.values.get(i).cloned().unwrap_or(V::Null)
    }

    /// Whether argument `i` is there and not null.
    pub fn has(&self, i: usize) -> bool {
        !matches!(self.values.get(i), None | Some(V::Null))
    }

    pub fn wrong(&self, what: impl std::fmt::Display) -> crate::Error {
        crate::Error::new(format!("{}: {what}", self.name), 0, 0)
    }

    fn wanted(&self, i: usize, what: &str) -> crate::Error {
        if i < self.values.len() {
            self.wrong(format!(
                "argument {} has to be {what}, not {}.",
                i + 1,
                type_name(&self.values[i])
            ))
        } else {
            self.wrong(format!(
                "argument {} is missing, it has to be {what}.",
                i + 1
            ))
        }
    }

    pub fn number(&self, i: usize) -> Res<f64> {
        match self.values.get(i) {
            Some(V::Num(n)) => Ok(*n),
            _ => Err(self.wanted(i, "a number")),
        }
    }

    pub fn number_or(&self, i: usize, fallback: f64) -> Res<f64> {
        if self.has(i) {
            self.number(i)
        } else {
            Ok(fallback)
        }
    }

    pub fn integer(&self, i: usize) -> Res<i64> {
        Ok(self.number(i)?.round() as i64)
    }

    pub fn integer_or(&self, i: usize, fallback: i64) -> Res<i64> {
        if self.has(i) {
            self.integer(i)
        } else {
            Ok(fallback)
        }
    }

    pub fn text(&self, i: usize) -> Res<&str> {
        match self.values.get(i) {
            Some(V::Str(s)) => Ok(s),
            _ => Err(self.wanted(i, "a text")),
        }
    }

    pub fn text_or<'b>(&'b self, i: usize, fallback: &'b str) -> Res<&'b str> {
        if self.has(i) {
            self.text(i)
        } else {
            Ok(fallback)
        }
    }

    pub fn object(&self, i: usize) -> Res<&Rc<std::cell::RefCell<Table>>> {
        match self.values.get(i) {
            Some(V::Obj(o)) => Ok(o),
            _ => Err(self.wanted(i, "an object")),
        }
    }

    pub fn callable(&self, i: usize) -> Res<V> {
        match self.values.get(i) {
            Some(value) if value.is_function() => Ok(value.clone()),
            _ => Err(self.wanted(i, "a function")),
        }
    }

    pub fn vector(&self, i: usize) -> Res<VecN> {
        match self.values.get(i) {
            Some(V::Vec(v)) => Ok(*v),
            _ => Err(self.wanted(i, "a vector")),
        }
    }
}

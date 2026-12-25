//! The values a running program works with.
//!
//! These are not the public [`crate::Value`]. A script's lists and objects are shared by reference (`let b = a`
//! then `b.push(1)` changes `a`) and its functions close over the scope they were made in, neither of which a plain
//! data enum can express. Values cross to the host as the public type at the host-call boundary and in results.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use crate::{Error, FunctionHandle, FunctionValue, Value, ast::FnDef};

pub(crate) type Res<T> = Result<T, Error>;

/// An error that doesn't know where it happened yet, the nearest `At` node on the way out says.
pub(crate) fn fail<T>(message: impl Into<String>) -> Res<T> {
    Err(Error::new(message, 0, 0))
}

/// Two to four numbers, with the value semantics of the C# vectors.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VecN {
    pub n: usize,
    pub c: [f32; 4],
}

impl PartialEq for VecN {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl VecN {
    pub fn from_slice(values: &[f32]) -> Option<VecN> {
        if !(2..=4).contains(&values.len()) {
            return None;
        }
        let mut c = [0.0; 4];
        c[..values.len()].copy_from_slice(values);
        Some(VecN { n: values.len(), c })
    }

    pub fn as_slice(&self) -> &[f32] {
        &self.c[..self.n]
    }

    pub fn map(self, f: impl Fn(f32) -> f32) -> VecN {
        let mut out = self;
        for x in &mut out.c[..self.n] {
            *x = f(*x);
        }
        out
    }
}

pub(crate) struct Closure {
    pub def: Arc<FnDef>,
    pub env: Env,
}

/// A function the host made available, `name` is what it was defined as.
pub(crate) struct Native {
    pub name: String,
    pub index: usize,
}

pub(crate) type PropGet = Box<dyn FnMut() -> Result<Value, String>>;
pub(crate) type PropSet = Box<dyn FnMut(&Value) -> Result<(), String>>;

/// A property of a host object, the C# `NativeValue`: the host's own value, read and written where it is.
pub(crate) struct Prop {
    pub name: String,
    get: RefCell<PropGet>,
    set: Option<RefCell<PropSet>>,
}

impl Prop {
    pub fn new(name: &str, get: PropGet, set: Option<PropSet>) -> Prop {
        Prop {
            name: name.to_string(),
            get: RefCell::new(get),
            set: set.map(RefCell::new),
        }
    }

    pub fn read(&self) -> Res<Value> {
        match self.get.try_borrow_mut() {
            Ok(mut get) => get().or_else(|e| fail(format!("{}: {e}", self.name))),
            Err(_) => fail(format!("'{}' is being read from inside itself.", self.name)),
        }
    }

    pub fn write(&self, value: &Value) -> Res<()> {
        let Some(set) = &self.set else {
            return fail(format!("'{}' can be read but not changed.", self.name));
        };
        match set.try_borrow_mut() {
            Ok(mut set) => set(value).or_else(|e| fail(format!("{}: {e}", self.name))),
            Err(_) => fail(format!(
                "'{}' is being changed from inside itself.",
                self.name
            )),
        }
    }
}

/// What a script sees where a value may be a host property: the property's current value, anything else as it is.
pub(crate) fn live(v: V, env: &Env) -> Res<V> {
    match v {
        V::Prop(prop) => Ok(from_public(&prop.read()?, env)),
        other => Ok(other),
    }
}

/// A function of the library, `print`, `math.sin`, or a method already bound to what it is called on (`list.push`).
pub(crate) struct Builtin {
    pub name: &'static str,
    pub recv: Option<V>,
}

#[derive(Clone)]
pub(crate) enum V {
    Null,
    Bool(bool),
    Num(f64),
    Str(Rc<str>),
    List(Rc<RefCell<Items>>),
    Obj(Rc<RefCell<Table>>),
    Vec(VecN),
    Func(Rc<Closure>),
    Builtin(Rc<Builtin>),
    /// A function the host defined, called by its place in the runtime's table.
    Native(Rc<Native>),
    /// A value the host owns, read and written through callbacks every time a script touches it.
    Prop(Rc<Prop>),
    /// A thing of the host's, which answers for its own members.
    Host(crate::host::HostRef),
    /// A function a host value handed out as one of its members.
    HostFn(Rc<crate::host::HostFn>),
}

impl V {
    pub fn text(s: impl AsRef<str>) -> V {
        V::Str(Rc::from(s.as_ref()))
    }
    pub fn list(items: Vec<V>) -> V {
        V::List(Rc::new(RefCell::new(Items(items))))
    }
    pub fn obj(map: Map<V>) -> V {
        V::Obj(Rc::new(RefCell::new(Table(map))))
    }
    pub fn is_function(&self) -> bool {
        matches!(
            self,
            V::Func(_) | V::Builtin(_) | V::Native(_) | V::HostFn(_)
        )
    }
}

/// What a list holds. It gives the items back to [`crate::release`] when it goes, see there.
#[derive(Clone, Default)]
pub(crate) struct Items(pub Vec<V>);

impl std::ops::Deref for Items {
    type Target = Vec<V>;
    fn deref(&self) -> &Vec<V> {
        &self.0
    }
}
impl std::ops::DerefMut for Items {
    fn deref_mut(&mut self) -> &mut Vec<V> {
        &mut self.0
    }
}
impl Drop for Items {
    fn drop(&mut self) {
        crate::release::release_values(std::mem::take(&mut self.0));
    }
}

/// What an object holds, the same way.
#[derive(Clone, Default)]
pub(crate) struct Table(pub Map<V>);

impl std::ops::Deref for Table {
    type Target = Map<V>;
    fn deref(&self) -> &Map<V> {
        &self.0
    }
}
impl std::ops::DerefMut for Table {
    fn deref_mut(&mut self) -> &mut Map<V> {
        &mut self.0
    }
}
impl Drop for Table {
    fn drop(&mut self) {
        crate::release::release_values(self.0.take_values());
    }
}

// ---------------------------------------------------------------- ordered map

const INDEXED_FROM: usize = 12;

/// Keys in the order they were first put in, found by a scan while small and by a hash index once they are many.
#[derive(Clone)]
pub(crate) struct Map<T> {
    entries: Vec<(Rc<str>, T)>,
    index: Option<HashMap<Rc<str>, usize>>,
}

impl<T> Default for Map<T> {
    fn default() -> Self {
        Map {
            entries: Vec::new(),
            index: None,
        }
    }
}

impl<T> Map<T> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    fn find(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self.entries.iter().position(|(k, _)| &**k == key),
        }
    }

    pub fn get(&self, key: &str) -> Option<&T> {
        self.find(key).map(|i| &self.entries[i].1)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut T> {
        self.find(key).map(|i| &mut self.entries[i].1)
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    /// Replaces in place when the key is there, adds at the end when it isn't.
    pub fn insert(&mut self, key: &str, value: T) -> Option<T> {
        if let Some(i) = self.find(key) {
            return Some(std::mem::replace(&mut self.entries[i].1, value));
        }
        let key: Rc<str> = Rc::from(key);
        if let Some(index) = &mut self.index {
            index.insert(key.clone(), self.entries.len());
        }
        self.entries.push((key, value));
        if self.index.is_none() && self.entries.len() > INDEXED_FROM {
            self.reindex();
        }
        None
    }

    pub fn remove(&mut self, key: &str) -> Option<T> {
        let at = self.find(key)?;
        let (_, value) = self.entries.remove(at);
        if self.index.is_some() {
            self.reindex();
        }
        Some(value)
    }

    fn reindex(&mut self) {
        self.index = Some(
            self.entries
                .iter()
                .enumerate()
                .map(|(i, (k, _))| (k.clone(), i))
                .collect(),
        );
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &T)> {
        self.entries.iter().map(|(k, v)| (&**k, v))
    }

    /// Empties the map, giving back what it held.
    pub fn take_values(&mut self) -> Vec<T> {
        self.index = None;
        std::mem::take(&mut self.entries)
            .into_iter()
            .map(|(_, v)| v)
            .collect()
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|(k, _)| &**k)
    }
}

// ---------------------------------------------------------------- scopes

pub(crate) struct Slot {
    pub value: V,
    pub constant: bool,
}

pub(crate) struct Scope {
    pub vars: RefCell<Map<Slot>>,
    pub parent: Option<Env>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        let values = self
            .vars
            .get_mut()
            .take_values()
            .into_iter()
            .map(|slot| slot.value)
            .collect();
        crate::release::release_scope(values, self.parent.take());
    }
}

pub(crate) type Env = Rc<Scope>;

pub(crate) fn new_scope(parent: Option<&Env>) -> Env {
    Rc::new(Scope {
        vars: RefCell::new(Map::new()),
        parent: parent.cloned(),
    })
}

/// Empties a scope that has run when nothing but functions in it holds on to it. A function made in a scope holds the
/// scope, and the scope holds the function, so neither would ever go by itself. Says whether something else holds it.
pub(crate) fn let_go(scope: &Env) -> bool {
    let holders = Rc::strong_count(scope) - 1;
    if holders == 0 {
        return false;
    }
    let own: usize = scope.vars.borrow().iter().map(|(_, slot)| holds(&slot.value, scope, 0)).sum();
    if own != holders {
        return true;
    }
    empty(scope);
    false
}

/// Drops what a scope holds.
pub(crate) fn empty(scope: &Env) {
    // Taken out first, dropping them looks at the scope again
    let gone = scope.vars.borrow_mut().take_values();
    drop(gone);
}

/// How many times a value that nobody else has holds on to `scope`.
fn holds(v: &V, scope: &Env, depth: usize) -> usize {
    const DEEP: usize = 16;
    match v {
        V::Func(closure) if Rc::strong_count(closure) == 1 => usize::from(Rc::ptr_eq(&closure.env, scope)),
        V::List(items) if depth < DEEP && Rc::strong_count(items) == 1 => {
            items.borrow().iter().map(|item| holds(item, scope, depth + 1)).sum()
        }
        V::Obj(map) if depth < DEEP && Rc::strong_count(map) == 1 => {
            map.borrow().iter().map(|(_, item)| holds(item, scope, depth + 1)).sum()
        }
        _ => 0,
    }
}

pub(crate) fn lookup(env: &Env, name: &str) -> Option<V> {
    let mut scope = Some(env);
    while let Some(s) = scope {
        if let Some(slot) = s.vars.borrow().get(name) {
            return Some(slot.value.clone());
        }
        scope = s.parent.as_ref();
    }
    None
}

pub(crate) fn resolve(env: &Env, name: &str) -> Option<Env> {
    let mut scope = Some(env);
    while let Some(s) = scope {
        if s.vars.borrow().contains_key(name) {
            return Some(s.clone());
        }
        scope = s.parent.as_ref();
    }
    None
}

pub(crate) fn declare(env: &Env, name: &str, value: V, constant: bool) -> Res<()> {
    let mut vars = env.vars.borrow_mut();
    if vars.contains_key(name) {
        return fail(format!(
            "There is a '{name}' already, use another name or assign to it."
        ));
    }
    vars.insert(name, Slot { value, constant });
    Ok(())
}

pub(crate) fn assign(env: &Env, name: &str, value: V) -> Res<V> {
    let Some(owner) = resolve(env, name) else {
        return fail(format!(
            "There is no '{name}' to assign to, declare it with let first.{}",
            crate::suggest::nearest(name, visible_names(env).iter().map(String::as_str))
        ));
    };
    let mut vars = owner.vars.borrow_mut();
    let Some(slot) = vars.get_mut(name) else {
        return fail(format!("There is no '{name}' to assign to."));
    };
    if slot.constant {
        return fail(format!("'{name}' is a constant, it can't be changed."));
    }
    if let V::Prop(prop) = &slot.value {
        prop.write(&to_public(&value, None))?;
        return Ok(value);
    }
    slot.value = value.clone();
    Ok(value)
}

pub(crate) fn visible_names(env: &Env) -> Vec<String> {
    let mut names = Vec::new();
    let mut scope = Some(env);
    while let Some(s) = scope {
        names.extend(s.vars.borrow().keys().map(str::to_string));
        scope = s.parent.as_ref();
    }
    names
}

// ---------------------------------------------------------------- what values are

pub(crate) fn type_name(v: &V) -> &'static str {
    match v {
        V::Null => "null",
        V::Bool(_) => "boolean",
        V::Num(_) => "number",
        V::Str(_) => "text",
        V::List(_) => "list",
        V::Obj(_) => "object",
        V::Vec(_) => "vector",
        V::Func(_) | V::Builtin(_) | V::Native(_) => "function",
        V::Prop(_) => "value",
        V::Host(_) => "host value",
        V::HostFn(_) => "function",
    }
}

/// What `typeof` says: the type, a host value's own name for itself.
pub(crate) fn type_label(v: &V) -> String {
    match v {
        V::Host(h) => h
            .try_borrow()
            .map_or_else(|_| "host value".into(), |h| h.type_name()),
        other => type_name(other).to_string(),
    }
}

/// Null, false, 0, an empty text and an empty list are false, anything else is true (an empty object is true).
pub(crate) fn is_truthy(v: &V) -> bool {
    match v {
        V::Null => false,
        V::Bool(b) => *b,
        V::Num(n) => *n != 0.0,
        V::Str(s) => !s.is_empty(),
        V::List(l) => !l.borrow().is_empty(),
        _ => true,
    }
}

/// Numbers, texts, booleans and vectors by what they are, lists, objects and functions by being the same one.
pub(crate) fn equal(a: &V, b: &V) -> bool {
    match (a, b) {
        (V::Null, V::Null) => true,
        (V::Num(x), V::Num(y)) => x == y,
        (V::Str(x), V::Str(y)) => x == y,
        (V::Bool(x), V::Bool(y)) => x == y,
        (V::Vec(x), V::Vec(y)) => x == y,
        (V::List(x), V::List(y)) => Rc::ptr_eq(x, y),
        (V::Obj(x), V::Obj(y)) => Rc::ptr_eq(x, y),
        (V::Func(x), V::Func(y)) => Rc::ptr_eq(x, y),
        (V::Builtin(x), V::Builtin(y)) => Rc::ptr_eq(x, y),
        (V::Native(x), V::Native(y)) => Rc::ptr_eq(x, y),
        (V::Prop(x), V::Prop(y)) => Rc::ptr_eq(x, y),
        (V::Host(x), V::Host(y)) => std::ptr::addr_eq(Rc::as_ptr(x), Rc::as_ptr(y)),
        (V::HostFn(x), V::HostFn(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

/// A number the way a script prints it: at most six digits after the point, none that are zeros.
pub(crate) fn fmt_num(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    let mut text = format!("{n:.6}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" { "0".into() } else { text }
}

/// How deep a list or object is shown; what is deeper is `...`. A value can hold itself, C# runs out of stack on that.
const MAX_TEXT_DEPTH: usize = 64;
/// How long the text of a list or object may get; the rest is left off and the text ends in `...`. Bounds a value that
/// holds itself twice over, which is more text than there is memory at 64 levels.
const MAX_TEXT_LEN: usize = 1 << 20;

/// A value as text, what `text()`, a template hole and `+` with a text make of it: C# `Values.Text`. A list is
/// `[a, b]`, a vector `vec(x, y)`, an object the block `ObjectValue.ToString` makes (see [`show`]).
pub(crate) fn text_of(v: &V) -> String {
    match v {
        V::List(_) | V::Obj(_) => {
            let mut out = String::new();
            show(&mut out, v, 0);
            if out.len() >= MAX_TEXT_LEN {
                out.push_str("...");
            }
            out
        }
        _ => {
            let mut out = String::new();
            show(&mut out, v, 0);
            out
        }
    }
}

/// Adds `v` to `out` the way `Values.Text` shows it, within [`MAX_TEXT_DEPTH`] and [`MAX_TEXT_LEN`].
///
/// An object is what C# `ObjectValue.ToString` writes: `{`, a line `  key: value,` for each member in the order they
/// were declared and `}`, every line ended with a newline (always `\n`, C# uses the platform's). A member is shown by its
/// `ToString`, so an object or a list in it is not indented again and a boolean is `True` or `False` there (the CLR's
/// spelling), where in a list, which shows its items with `Values.Text`, it is `true`. This is a display, `to_text` and
/// `write_value` are what write a value as source.
fn show(out: &mut String, v: &V, depth: usize) {
    if out.len() >= MAX_TEXT_LEN {
        return;
    }
    if depth > MAX_TEXT_DEPTH {
        out.push_str("...");
        return;
    }
    match v {
        V::Null => out.push_str("null"),
        V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        V::Num(n) => out.push_str(&fmt_num(*n)),
        V::Str(s) => out.push_str(s),
        V::Func(f) => match &f.def.name {
            Some(name) => {
                out.push_str("func ");
                out.push_str(name);
            }
            None => out.push_str("func"),
        },
        V::Builtin(_) | V::Native(_) | V::HostFn(_) => out.push_str("func"),
        V::Host(h) => out.push_str(
            &h.try_borrow()
                .map_or_else(|_| "host value".into(), |h| h.describe()),
        ),
        V::Prop(p) => out.push_str(
            &p.read()
                .map_or_else(|_| "null".into(), |v| crate::write_value(&v)),
        ),
        V::List(items) => {
            out.push('[');
            for (i, item) in items.borrow().iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                show(out, item, depth + 1);
            }
            out.push(']');
        }
        V::Vec(vector) => {
            out.push('(');
            for (i, n) in vector.as_slice().iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&fmt_num(f64::from(*n)));
            }
            out.push(')');
        }
        V::Obj(map) => {
            out.push_str("{\n");
            for (key, item) in map.borrow().iter() {
                if out.len() >= MAX_TEXT_LEN {
                    return;
                }
                out.push_str("  ");
                out.push_str(&key.to_string());
                out.push_str(": ");
                match item {
                    V::Bool(true) => out.push_str("True"),
                    V::Bool(false) => out.push_str("False"),
                    other => show(out, other, depth + 1),
                }
                out.push_str(",\n");
            }
            out.push_str("}\n");
        }
    }
}

// ---------------------------------------------------------------- the boundary with the public Value

const MAX_EXPORT_DEPTH: usize = 64;

/// A value for the host. A function becomes a [`FunctionValue`] carrying its source and, when a registry is given,
/// a handle the runtime can call it by later.
pub(crate) fn to_public(v: &V, registry: Option<&mut dyn FnMut(&Rc<Closure>) -> FunctionHandle>) -> Value {
    let mut registry = registry;
    export(v, &mut registry, 0)
}

fn export(
    v: &V,
    registry: &mut Option<&mut dyn FnMut(&Rc<Closure>) -> FunctionHandle>,
    depth: usize,
) -> Value {
    if depth > MAX_EXPORT_DEPTH {
        return Value::Null;
    }
    match v {
        V::Null => Value::Null,
        V::Bool(b) => Value::Bool(*b),
        V::Num(n) => Value::Number(*n),
        V::Str(s) => Value::String(s.to_string()),
        V::Vec(v) => Value::Vector(v.as_slice().to_vec()),
        V::List(items) => Value::Array(
            items
                .borrow()
                .iter()
                .map(|item| export(item, registry, depth + 1))
                .collect(),
        ),
        V::Obj(map) => Value::Object(
            map.borrow()
                .iter()
                .map(|(k, item)| (k.to_string(), export(item, registry, depth + 1)))
                .collect(),
        ),
        V::Func(closure) => Value::Function(FunctionValue {
            name: closure.def.name.clone(),
            params: closure.def.params.clone(),
            body: closure.def.body.clone(),
            defaults: closure.def.defaults.clone(),
            handle: registry.as_mut().map(|register| register(closure)),
        }),
        V::Prop(p) => p.read().unwrap_or(Value::Null),
        V::Host(h) => h.try_borrow().map_or_else(
            |_| Value::String("host value".into()),
            |h| h.data().unwrap_or_else(|| Value::String(h.describe())),
        ),
        V::HostFn(f) => Value::Function(FunctionValue {
            name: Some(f.name.clone()),
            params: Vec::new(),
            body: Vec::new(),
            defaults: Vec::new(),
            handle: None,
        }),
        V::Native(n) => Value::Function(FunctionValue {
            name: Some(n.name.clone()),
            params: Vec::new(),
            body: Vec::new(),
            defaults: Vec::new(),
            handle: None,
        }),
        V::Builtin(b) => Value::Function(FunctionValue {
            name: Some(b.name.to_string()),
            params: Vec::new(),
            body: Vec::new(),
            defaults: Vec::new(),
            handle: None,
        }),
    }
}

/// A value from the host. A vector of anything but two to four numbers becomes a list of numbers, a function
/// from the host (source only, no scope) closes over `env`.
pub(crate) fn from_public(value: &Value, env: &Env) -> V {
    import(value, env, 0)
}

/// How deep a value from the host is taken in; deeper than that is null.
const MAX_IMPORT_DEPTH: usize = 4_096;

/// A value from the host that can hold host values.
pub(crate) fn import_live(value: &crate::host::HostData, env: &Env) -> V {
    import_live_at(value, env, 0)
}

fn import_live_at(value: &crate::host::HostData, env: &Env, depth: usize) -> V {
    use crate::host::HostData;
    if depth > MAX_IMPORT_DEPTH {
        return V::Null;
    }
    match value {
        HostData::Value(plain) => import(plain, env, depth),
        HostData::Host(host) => V::Host(host.clone()),
        HostData::List(items) => V::list(
            items
                .iter()
                .map(|item| import_live_at(item, env, depth + 1))
                .collect(),
        ),
        HostData::Object(entries) => {
            let mut map = Map::new();
            for (key, item) in entries {
                map.insert(key, import_live_at(item, env, depth + 1));
            }
            V::obj(map)
        }
    }
}

fn import(value: &Value, env: &Env, depth: usize) -> V {
    if depth > MAX_IMPORT_DEPTH {
        return V::Null;
    }
    match value {
        Value::Null => V::Null,
        Value::Bool(b) => V::Bool(*b),
        Value::Number(n) => V::Num(*n),
        Value::String(s) => V::text(s),
        Value::Measure(..) => V::text(&crate::write_value(value)),
        Value::Array(items) => V::list(items.iter().map(|i| import(i, env, depth + 1)).collect()),
        Value::Object(entries) => {
            let mut map = Map::new();
            for (k, item) in entries {
                map.insert(k, import(item, env, depth + 1));
            }
            V::obj(map)
        }
        Value::Vector(values) => match VecN::from_slice(values) {
            Some(v) => V::Vec(v),
            None => V::list(values.iter().map(|n| V::Num(f64::from(*n))).collect()),
        },
        Value::Function(f) => V::Func(Rc::new(Closure {
            def: Arc::new(FnDef {
                name: f.name.clone(),
                params: f.params.clone(),
                defaults: f.defaults.clone(),
                body: f.body.clone(),
            }),
            env: env.clone(),
        })),
    }
}

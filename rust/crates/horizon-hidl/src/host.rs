//! Objects the host hands to scripts, with members that are the host's own.
//!
//! This is the C# `Natives.Object(("health", Natives.Property(() => ...)), ("hurt", Natives.Action(...)))`: a
//! script reads `fight.health` and gets what the host says at that moment, writes `fight.health = 5` and the host's
//! setter runs, and calls `fight.hurt(30)` and the host's function runs. A property without a setter says it can be
//! read but not changed, as in C#.
//!
//! What a getter or a function returns is a plain [`Value`]. A script that spreads the object (`{ ...fight }`) or
//! hands it to the host gets what each property was then, not the properties themselves, as in C#.

use std::{cell::RefCell, rc::Rc};

use crate::{Value, interp::NativeFn, value::*};

type Function = Box<dyn FnMut(&[Value]) -> Result<Value, String>>;

pub(crate) enum Member {
    Value(Value),
    Function(Function),
    Property(PropGet, Option<PropSet>),
    Object(HostObject),
}

/// What a host makes available to scripts as an object, see [`Runtime::define_object`](crate::Runtime::define_object).
///
/// ```
/// use horizon_hidl::{HostObject, Runtime, Value};
/// use std::{cell::Cell, rc::Rc};
///
/// let health = Rc::new(Cell::new(100.0));
/// let (read, write, hurt) = (health.clone(), health.clone(), health.clone());
/// let mut runtime = Runtime::new();
/// runtime.define_object(
///     "fight",
///     HostObject::new()
///         .property_mut(
///             "health",
///             move || Ok(Value::Number(read.get())),
///             move |v| match v {
///                 Value::Number(n) => Ok(write.set(*n)),
///                 _ => Err("a number".to_string()),
///             },
///         )
///         .function("hurt", move |args| match args.first() {
///             Some(Value::Number(n)) => Ok(Value::Number(hurt.replace(hurt.get() - n) - n)),
///             _ => Err("hurt takes a number".to_string()),
///         }),
/// );
/// let result = runtime.run("fight.hurt(30); fight.health", |_, _| Ok(Value::Null)).unwrap();
/// assert_eq!(result, Value::Number(70.0));
/// ```
#[derive(Default)]
pub struct HostObject {
    pub(crate) members: Vec<(String, Member)>,
}

impl HostObject {
    pub fn new() -> Self {
        Self::default()
    }

    fn put(mut self, name: &str, member: Member) -> Self {
        self.members.retain(|(n, _)| n != name);
        self.members.push((name.to_string(), member));
        self
    }

    /// A value that stays as it is (`round`, a name, a list of names).
    pub fn value(self, name: &str, value: Value) -> Self {
        self.put(name, Member::Value(value))
    }

    /// A function scripts call as `object.name(...)`. The error text it returns is what the script's error says.
    pub fn function<F>(self, name: &str, function: F) -> Self
    where
        F: FnMut(&[Value]) -> Result<Value, String> + 'static,
    {
        self.put(name, Member::Function(Box::new(function)))
    }

    /// A value the host owns that scripts can read, whenever they read it.
    pub fn property<G>(self, name: &str, get: G) -> Self
    where
        G: FnMut() -> Result<Value, String> + 'static,
    {
        self.put(name, Member::Property(Box::new(get), None))
    }

    /// A value the host owns that scripts can read and write.
    pub fn property_mut<G, S>(self, name: &str, get: G, set: S) -> Self
    where
        G: FnMut() -> Result<Value, String> + 'static,
        S: FnMut(&Value) -> Result<(), String> + 'static,
    {
        self.put(name, Member::Property(Box::new(get), Some(Box::new(set))))
    }

    /// An object inside the object (`fight.player.health`).
    pub fn object(self, name: &str, object: HostObject) -> Self {
        self.put(name, Member::Object(object))
    }
}

impl crate::interp::Core {
    /// The script value of a host object. Its functions are put in the table of host functions and are called from
    /// there, its properties are held by the object.
    pub(crate) fn host_object(&mut self, path: &str, object: HostObject) -> V {
        let mut map = Map::new();
        for (name, member) in object.members {
            let full = format!("{path}.{name}");
            let value = match member {
                Member::Value(value) => from_public(&value, &self.builtins),
                Member::Function(function) => self.native(&full, NativeFn::Plain(function)),
                Member::Property(get, set) => V::Prop(std::rc::Rc::new(Prop::new(&full, get, set))),
                Member::Object(inner) => self.host_object(&full, inner),
            };
            map.insert(&name, value);
        }
        V::obj(map)
    }

    /// A host function as a script value.
    pub(crate) fn native(&mut self, name: &str, function: NativeFn) -> V {
        let index = self.natives.len();
        self.natives.push(Some(function));
        V::Native(std::rc::Rc::new(Native {
            name: name.to_string(),
            index,
        }))
    }
}

// ---------------------------------------------------------------- values the host answers for

/// A host value as scripts hold it, shared with the host that made it.
pub type HostRef = Rc<RefCell<dyn HostValue>>;

/// A host function a member hands out: `thing.frames("walk")`. It is `Fn`, what it changes it keeps behind a
/// `RefCell` or a `Cell`, as the host value it belongs to does.
pub type HostFunction = Rc<dyn Fn(&[Value]) -> Result<HostData, String>>;

/// A host function that takes live values: the arguments it is handed keep the host values among them as the
/// [`HostRef`]s they are, which a [`HostFunction`] gets as text. `layout.add(component)` where `component` is a thing
/// of the host's, and not a description of it.
pub type LiveFunction = Rc<dyn Fn(&[HostData]) -> Result<HostData, String>>;

/// A value as it goes between a script and the host when it can hold things of the host's: a plain [`Value`], a host
/// value as the [`HostRef`] it is (so the host can tell which one it is, [`Rc::ptr_eq`], and get it back with
/// [`host_with`]), or a list or an object with host values somewhere inside. A list or an object that has none is
/// a [`HostData::Value`], whatever it is nested in.
///
/// It is what a host function returns ([`HostFunction`]), what a live host function takes
/// ([`LiveFunction`], [`Runtime::define_live_function`](crate::Runtime::define_live_function)), what a live host
/// callback ([`Runtime::run_live`](crate::Runtime::run_live)) takes and gives, and what [`HostValue::set_live`]
/// is set to. The plain callbacks keep getting plain values: a host value is its [`HostValue::data`] there, or the
/// text of its [`describe`](HostValue::describe).
#[derive(Clone)]
#[non_exhaustive]
pub enum HostData {
    Value(Value),
    Host(HostRef),
    /// A list with a host value in it (at any depth).
    List(Vec<HostData>),
    /// An object with a host value in it (at any depth), in the order it was written.
    Object(Vec<(String, HostData)>),
}

impl HostData {
    /// What a plain callback sees of it: a host value is its [`HostValue::data`] or the text of its description.
    pub fn to_value(&self) -> Value {
        match self {
            HostData::Value(value) => value.clone(),
            HostData::Host(host) => host_value(host),
            HostData::List(items) => Value::Array(items.iter().map(HostData::to_value).collect()),
            HostData::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(key, item)| (key.clone(), item.to_value()))
                    .collect(),
            ),
        }
    }

    /// The host value, when it is one.
    pub fn as_host(&self) -> Option<&HostRef> {
        match self {
            HostData::Host(host) => Some(host),
            _ => None,
        }
    }

    /// The plain value, when there is no host value in it.
    pub fn as_value(&self) -> Option<&Value> {
        match self {
            HostData::Value(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn plain(self) -> Value {
        match self {
            HostData::Value(value) => value,
            other => other.to_value(),
        }
    }
}

/// What a host value is to a plain callback.
fn host_value(host: &HostRef) -> Value {
    match host.try_borrow() {
        Ok(host) => host
            .data()
            .unwrap_or_else(|| Value::String(host.describe())),
        Err(_) => Value::String("host value".into()),
    }
}

/// Whether two handles are the same host value.
pub fn same_host(a: &HostRef, b: &HostRef) -> bool {
    Rc::ptr_eq(a, b)
}

/// Runs `with` on the host value a handle holds when it is a `T`, `None` for another type or a value that is busy
/// (borrowed already). What the C# host does with a cast, `if (value is UISprite sprite)`.
pub fn host_with<T: HostValue, R>(host: &HostRef, with: impl FnOnce(&mut T) -> R) -> Option<R> {
    let mut held = host.try_borrow_mut().ok()?;
    let any: &mut dyn std::any::Any = &mut *held;
    any.downcast_mut::<T>().map(with)
}

impl From<Vec<HostData>> for HostData {
    fn from(items: Vec<HostData>) -> Self {
        HostData::List(items)
    }
}

impl From<Value> for HostData {
    fn from(value: Value) -> Self {
        HostData::Value(value)
    }
}

impl From<HostRef> for HostData {
    fn from(host: HostRef) -> Self {
        HostData::Host(host)
    }
}

/// What asking a [`HostValue`] for a member comes to.
pub enum HostMember {
    /// It hasn't got one by that name, a script reads null.
    Missing,
    Value(Value),
    Host(HostRef),
    Function(HostFunction),
    /// A function that takes the host values it is called with as they are.
    Live(LiveFunction),
}

impl From<Value> for HostMember {
    fn from(value: Value) -> Self {
        HostMember::Value(value)
    }
}

/// A value whose members its host answers for, the C# `IHostValue`: a thing of the host's own (a sprite, a layout,
/// a mask) rather than an object of HIDL. `thing.name` asks [`get`](HostValue::get), `thing.name = value` asks
/// [`set`](HostValue::set), and a member that is a [`HostMember::Function`] is called like any other function
/// (`thing.name(1, 2)`). `"name" in thing` and `has(thing, "name")` ask whether `get` has more than null for the
/// name, `let { a, b } = thing` takes members out one by one, and `typeof(thing)` is its
/// [`type_name`](HostValue::type_name). A script can hold it, pass it on and hand it back to the host's functions,
/// the host sees it as the text of its [`describe`](HostValue::describe) where a plain [`Value`] is wanted
/// (a [`Value`] has no way to carry one).
///
/// ```
/// use horizon_hidl::{HostMember, HostValue, Runtime, Value, host_ref};
///
/// struct Sprite;
/// impl HostValue for Sprite {
///     fn type_name(&self) -> String {
///         "sprite".into()
///     }
///     fn get(&mut self, member: &str) -> HostMember {
///         match member {
///             "width" => Value::Number(32.0).into(),
///             "has" => HostMember::Function(std::rc::Rc::new(|args: &[Value]| match args {
///                 [Value::String(name)] => Ok(Value::Bool(name == "walk").into()),
///                 _ => Err("has takes a name".to_string()),
///             })),
///             _ => HostMember::Missing,
///         }
///     }
/// }
///
/// let mut runtime = Runtime::new();
/// runtime.define_host("sprite", host_ref(Sprite));
/// let value = runtime.run("[sprite.width, sprite.has(\"walk\"), typeof(sprite)]", |_, _| Ok(Value::Null)).unwrap();
/// assert_eq!(
///     value,
///     Value::Array(vec![Value::Number(32.0), Value::Bool(true), Value::String("sprite".into())])
/// );
/// ```
pub trait HostValue: std::any::Any {
    /// What it is called in an error and by `typeof()`.
    fn type_name(&self) -> String;

    /// A member, [`HostMember::Missing`] for one it hasn't got.
    fn get(&mut self, member: &str) -> HostMember;

    /// Sets a member. The error text is what the script's error says. Nothing can be set unless this says it can.
    fn set(&mut self, member: &str, _value: &Value) -> Result<(), String> {
        Err(format!("{member} of a {} can't be set.", self.type_name()))
    }

    /// [`set`](HostValue::set) with the host values a script sets it to kept (`panel.root = component`). It
    /// is what a script's assignment calls; the default hands what [`set`](HostValue::set) takes of it, host values as
    /// their [`data`](HostValue::data) or description.
    fn set_live(&mut self, member: &str, value: &HostData) -> Result<(), String> {
        self.set(member, &value.to_value())
    }

    /// What a text made of it says (`text(thing)`, `"a" + thing`), the type name unless it has more to say.
    fn describe(&self) -> String {
        self.type_name()
    }

    /// What it is as plain data where only a [`Value`] can go (a plain host callback's arguments, what
    /// [`Runtime::get`](crate::Runtime::get) and a `run` give back), `None` for a thing that is only its
    /// [`describe`](HostValue::describe) text. A sprite of the host's that is a path and a size can say so here, and
    /// a typed value can be its [`ToHidl`](crate::ToHidl) value.
    fn data(&self) -> Option<Value> {
        None
    }
}

/// A host value made ready to hand to scripts.
pub fn host_ref<T: HostValue + 'static>(value: T) -> HostRef {
    Rc::new(RefCell::new(value))
}

/// A host function of a member, as a script's value.
pub(crate) struct HostFn {
    pub name: String,
    pub call: HostCall,
}

pub(crate) enum HostCall {
    Plain(HostFunction),
    Live(LiveFunction),
}

impl crate::interp::Core {
    /// What a member of a host value is to a script.
    pub(crate) fn host_member(&self, member: HostMember, name: &str, env: &Env) -> V {
        match member {
            HostMember::Missing => V::Null,
            HostMember::Value(value) => from_public(&value, env),
            HostMember::Host(host) => V::Host(host),
            HostMember::Function(call) => V::HostFn(Rc::new(HostFn {
                name: name.to_string(),
                call: HostCall::Plain(call),
            })),
            HostMember::Live(call) => V::HostFn(Rc::new(HostFn {
                name: name.to_string(),
                call: HostCall::Live(call),
            })),
        }
    }
}

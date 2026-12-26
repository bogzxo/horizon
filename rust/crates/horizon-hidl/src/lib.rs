//! HIDL, Horizon's embedded data and scripting language, for `.hor` files.
//!
//! This is the Rust port of `Horizon.HIDL` (C#): the same lexer, preprocessor, grammar, scoping rules and standard
//! library, so a script that runs there runs here. [`parse`] reads a data file, [`run_with_host`] runs a script
//! and hands back what it declared, and a [`Runtime`] keeps a program alive so the host can call into it.
//!
//! # Host calls
//!
//! A call to a name the script never declared (`compositor.label({ ... })`, `label(...)`) goes to the host callback
//! by its dotted name, with the arguments as [`Value`]s. What the host returns is the value of the call. A closure
//! written in the script and passed to the host (an `on_pressed: func() { ... }`) arrives as a [`Value::Function`]
//! with a `handle`, which [`Runtime::call`] runs later.
//!
//! # Includes
//!
//! `include("path")` runs a file in a scope of its own and gives back an object of what it declared, relative to the
//! file that includes it (`.` and `..` worked out, `/` separators). With [`run_with_host_and_resolver`] or
//! [`Runtime::run_with_resolver`] the resolver is handed the resolved path and returns the text, so files can come
//! from anywhere (a content store, memory). Without a resolver the call goes to the host as `__include__`. A file
//! that includes itself, however indirectly, is an error, and a parsed file is kept by its text, so including it
//! again costs nothing. An error in an included file says which file, once.
//!
//! # Where this differs from the C# runtime
//!
//! * Numbers are `f64`, not 32-bit floats. Results are the same to about seven digits, text made of a number
//!   (`text(x)`, templates) rounds to six places as the C# does, and `vec` components are `f32` as there.
//! * Single-quoted texts (`'abc'`) are read too; the C# lexer only has `"abc"` and backticks.
//! * Positions and lengths in texts count characters, the C# counts UTF-16 units.
//! * `sort` is stable, and `sort(f)` calls `f` once for each item, not once for each comparison.
//! * `random` comes from a small generator seeded once for each runtime, not from `System.Random`.
//! * Host objects are live where the host makes them so: [`Runtime::define_object`] takes a [`HostObject`] whose
//!   members are values, functions, nested objects and properties with a getter (and a setter), the C#
//!   `Natives.Object(("health", Natives.Property(..)), ("hurt", Natives.Action(..)))`. A script reads and writes
//!   `fight.health` where the host keeps it, `fight.hurt(30)` calls the host, and the object is a constant of the
//!   library (`fight = 1` is an error). A spread, `values`, `entries`, a `for` and what is handed to the host take
//!   the properties' values at that moment, as C# unwraps a `NativeValue` there. [`Runtime::define_function`],
//!   [`Runtime::define_value`] and [`Runtime::define_property`] are the top-level counterparts, and
//!   [`Runtime::set_handle_properties`] is the opt-in for tagged handle objects that go through the host callback.
//!   A thing of the host's own that answers for its members (the C# `IHostValue`: a sprite, a mask, a layout) is a
//!   [`HostValue`], made ready with [`host_ref`] and given to scripts by [`Runtime::define_host`] or handed out by
//!   another host value ([`HostMember::Host`], [`HostData::Host`]); `thing.name`, `thing.name = v`, `thing.f(..)`,
//!   `"name" in thing`, `has(thing, "name")`, `let { name } = thing` and `typeof(thing)` ask it. What is not ported
//!   is `HIDLInterop` (`dotnet.type(..)`, a bridge to .NET types by reflection): Rust has no reflection, so a host
//!   lists the members it exposes. A callback that needs the host values themselves (which one it is, what it is
//!   holding) is a live one: [`Runtime::run_live`], [`Runtime::call_live`], [`Runtime::define_live_function`] and
//!   [`HostMember::Live`] take and return [`HostData`], where a host value is the [`HostRef`] it was made with, in a
//!   list or an object too ([`host_with`] gets the type back, [`same_host`] says whether two are one), and
//!   [`HostValue::set_live`] is what `thing.name = other` calls. The plain callbacks keep getting plain
//!   [`Value`]s, which can't carry a host value: it is its [`data`](HostValue::data) there, or the text of its
//!   [`describe`](HostValue::describe).
//! * Typed data is read and written through [`ToHidl`] and [`FromHidl`], which a type gets from [`hidl_data!`] (its
//!   members listed once, with optional names and comments) or [`hidl_enum!`], where C#'s `HIDLSerializer` reads
//!   members by reflection and its `HidlName`, `HidlComment` and `HidlIgnore` attributes. The behavior is the same
//!   (snake_case names, a missing or unreadable key leaves the field as it was, collections cleared and filled, enums
//!   by name without regard to case), but a field is only written if it is listed, where C# writes every public
//!   one and `HidlIgnore` takes it out. Numbers are rounded to the nearest whole one when read into an integer.
//!   [`HidlDocument`] and [`HidlObject`] write files as the C# classes do; [`write_styled`] is the C# `HIDLWriter`
//!   (short lists on a line, commas after the last item on request) where [`write_value`] keeps the text this crate
//!   has always written.
//! * The source map ([`Runtime::with_source_map`]) records, for what a program declares, where each name, key and
//!   list item was written, its value span, whether it is a literal an editor can rewrite and its `@doc` text,
//!   file by file through includes, and carries places through spreads. C# keeps its map per object with a weak table;
//!   this one keys by the object's identity and drops what has been freed. [`read_docs`] lists the `@doc` and
//!   `@comment` of a source without running it. A list's places are by position, so a list changed after it was made
//!   (`insert`, `remove`) keeps the places it had in the order it had them.
//! * Errors: [`Runtime::last_diagnostic`] gives the message, the file (an include's, not just the top one), line,
//!   column and the length of the token to underline. An [`Error`] from an include also still says `in 'file':` at the
//!   front of its message, as before.
//! * For editors and tools: [`parse_all`] (every mistake of a program, and what parsed), [`read_defines`] and
//!   [`is_layout`] (what a file defines, unrun), [`Runtime::evaluate`] (worked or not, as text), [`Runtime::to_text`]
//!   (what a program declared as source), [`read_data`]/[`write_data`] (a file that is one literal declaration, the
//!   C# `HidlData`) with its JSON bridge [`from_json`]/[`to_json`] (every digit of a number kept, UTF-8 as bytes
//!   in the `_bytes` variants, [`from_json_compact`] for the layout the engine saves its levels in), [`serialize`] and
//!   [`deserialize`] (a [`ToHidl`]/[`FromHidl`] type as that layout, the C# `HidlData.Serialize`), and [`lex_lenient`], the lenient lexer of C# (tokens for colours with their place,
//!   never an error, [`SyntaxToken`] and [`TokenKind`]).
//! * `reset()` (and [`Runtime::reset`]) empties the program's declarations and its source map, and leaves the
//!   defines and the host's functions. A function handed out before keeps working with the scope it closed over.
//! * The parser and the evaluator measure the stack they use and stop with an error at a budget (384 KiB unless
//!   [`Runtime::with_stack_budget`] says otherwise), so a script of ten thousand `(` or a function that calls
//!   itself through a long chain of closures is an error and not a crash on a small stack. A chain of more than a
//!   thousand operators or calls (`a.b.c...`, `1 + 1 + ...`) is an error too. `merge` stops merging at 64 levels
//!   (the upper object wins from there, which also ends a cycle), a value from the host is read to 256 levels
//!   and one written to 256, and a value is exported to the host to 64 levels (`null` below, as an object that
//!   contains itself needs). A list or an object nested deeper than a stack could drop in one go (a million levels
//!   of `x = [x]`) is let go of by a queue, not by recursion.
//! * The earlier Rust-only spellings are gone because the C# language has none of them: `fn`/`function`, `str`,
//!   `num`, `to_number`, `type`, `log`, assigning to a name that was never declared (it is an error, as there), and
//!   `definition("x")` of a name that isn't defined is `null`, not an empty text.
//! * Recursion is limited to 256 calls as there, and by the stack budget described above where a small stack
//!   would run out first.
//! * Lists and objects are shared by reference inside a program and closures keep their scope alive with `Rc`; a
//!   closure stored in the scope it closes over is not freed until the [`Runtime`] is. Programs are short-lived
//!   so this is not collected.
//!
//! Everything in the language that is not listed here is meant to behave exactly as the C# does, down to the
//! scoping (`if` and `while` bodies share the scope around them) and the wording of the errors.

mod ast;
mod data;
mod declared;
mod docs;
mod document;
pub mod documents;
mod host;
mod interop;
mod interp;
mod json;
mod lexer;
mod library;
mod parser;
mod preprocess;
mod release;
mod rings;
mod source_map;
mod stack;
mod suggest;
mod syntax;
mod value;
mod writer;

pub use data::{
    DataError, MAX_DATA_DEPTH, deserialize, deserialize_bytes, from_json, from_json_bytes,
    from_json_compact, from_json_literal, read_data, read_data_bytes, serialize, to_json,
    to_json_bytes, write_data,
};
pub use declared::{read_declarations, read_some_declarations};
pub use docs::{DocEntry, read_docs};
pub use document::{HidlDocument, HidlObject, Item, write_styled};
pub use host::{
    HostData, HostFunction, HostMember, HostObject, HostRef, HostValue, LiveFunction, host_ref,
    host_with, same_host,
};
pub use interop::{FromHidl, ToHidl, member, snake_case};
pub use source_map::{Diagnostic, SourceLocation, SourceSpan, Step};
pub use syntax::{SyntaxToken, TokenKind, is_keyword, lex_lenient};

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    sync::{Arc, atomic::AtomicBool},
};

pub use ast::{ArrayItem, Expr, FnDef, ObjectEntry, Pos, Site, Span, Stmt};

/// A value a program works with or hands to the host.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    /// Ordered object/map (preserves insertion order).
    Object(Vec<(String, Value)>),
    /// Numeric vector (`vec(x, y)` to `vec(x, y, z, w)`).
    Vector(Vec<f32>),
    /// A number with its unit, as scenes and prefabs have it (`90deg`). Programs run here have no units.
    Measure(f64, Unit),
    /// A function of the script, or of the library. See [`FunctionValue`].
    Function(FunctionValue),
}

/// What a [`Value::Measure`] is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Degrees,
    Seconds,
    Milliseconds,
    Pixels,
    Points,
    Ems,
    Frames,
    Percent,
}

impl Unit {
    const ALL: [(Unit, &'static str); 8] = [
        (Unit::Degrees, "deg"),
        (Unit::Seconds, "s"),
        (Unit::Milliseconds, "ms"),
        (Unit::Pixels, "px"),
        (Unit::Points, "pt"),
        (Unit::Ems, "em"),
        (Unit::Frames, "fr"),
        (Unit::Percent, "%"),
    ];

    /// The unit with this ending.
    pub fn of(ending: &str) -> Option<Unit> {
        Self::ALL.iter().find(|(_, e)| *e == ending).map(|(unit, _)| *unit)
    }

    /// How it is written behind the number.
    pub fn ending(self) -> &'static str {
        Self::ALL.iter().find(|(unit, _)| *unit == self).map_or("", |(_, ending)| ending)
    }
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(v) => Some(v),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Object(v) => Some(v),
            _ => None,
        }
    }
}

/// A function that left the program. Its source is here to read; to run it, give the value back to the
/// [`Runtime`] it came from ([`Runtime::call`]).
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionValue {
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub defaults: Vec<Option<Expr>>,
    /// What [`Runtime::call`] finds the function by. `None` for a function of the library and for one that came
    /// out of [`run_with_host`], which is over by the time anyone has it.
    pub handle: Option<FunctionHandle>,
}

/// Which function of which [`Runtime`] a [`FunctionValue`] is. The runtime keeps the function for as long as a copy
/// of its handle is around.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionHandle(pub(crate) std::sync::Arc<u64>);

/// What went wrong, and where in the source (`line` is 0 when that isn't known).
#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl Error {
    pub(crate) fn new(message: impl Into<String>, line: u32, column: u32) -> Self {
        Self {
            message: message.into(),
            line: line as usize,
            column: column as usize,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "{} (line {}, col {})",
                self.message, self.line, self.column
            )
        } else {
            write!(f, "{}", self.message)
        }
    }
}

impl std::error::Error for Error {}

impl From<Error> for String {
    fn from(error: Error) -> String {
        error.to_string()
    }
}

type Host<'a> = interp::HostCallback<'a>;
type Resolver<'a> = &'a mut dyn FnMut(&str) -> Result<String, String>;

/// A program that stays alive between calls: what it declared is still there for the next [`run`](Runtime::run), and
/// the functions it made can be called from the host. Not `Send`, a script's lists and closures are shared inside
/// of it.
pub struct Runtime {
    core: interp::Core,
}

/// Programs that were parsed ahead, on whichever thread there is time, for a [`Runtime`] to take instead of parsing the
/// same text once more.
#[derive(Clone, Default)]
pub struct Parsed(HashMap<String, Arc<Vec<Stmt>>>);

impl Parsed {
    /// Parses `source`, a program or a file that one includes. What can't be parsed is left out, so that the runtime
    /// says what is wrong with it. So is what only counts with defines from elsewhere, as its text is another one then.
    pub fn add(&mut self, source: &str) {
        let Ok(processed) = preprocess::process(source, &mut BTreeMap::new()) else {
            return;
        };
        if let Ok(program) = parser::parse_program(&processed, parser::ParseOptions::default()) {
            self.0.insert(processed, Arc::new(program));
        }
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Default for Runtime {
    fn default() -> Self {
        Self::new()
    }
}

/// Object key reserved for host references in runtimes that opt into property access.
pub const HANDLE_KEY: &str = "\0horizon.handle";

impl Runtime {
    /// Opt in to host-backed properties on tagged handle objects. Ordinary scripts keep
    /// their normal number semantics. The host validates each handle and property.
    pub fn set_handle_properties(&mut self, enabled: bool) {
        self.core.handle_properties = enabled;
    }

    pub fn new() -> Self {
        Runtime {
            core: interp::Core::new(BTreeMap::new()),
        }
    }

    /// What is defined (`#if name`, `defined("name")`) before the program says anything.
    pub fn with_defines(mut self, defines: BTreeMap<String, String>) -> Self {
        self.core.defines = defines;
        self
    }

    pub fn define(&mut self, name: &str, value: &str) {
        self.core
            .defines
            .insert(name.to_string(), value.to_string());
    }

    /// The path of the program being run, for includes to be relative to and for `include` cycle checks.
    pub fn with_source_name(mut self, name: impl Into<String>) -> Self {
        self.core.source_name = Some(name.into());
        self
    }

    /// How much stack, in bytes, a run (and a parse) may use before it stops with an error instead of running off the
    /// end of it. The default fits well inside the 1 MiB of WebAssembly's stack and of a Windows main thread; a host
    /// running on a bigger or a smaller stack can say so.
    pub fn with_stack_budget(mut self, bytes: usize) -> Self {
        self.core.stack_budget = bytes;
        self
    }

    /// Keeps where the program wrote what it declared, see [`declaration`](Runtime::declaration) and
    /// [`locate`](Runtime::locate). It costs a little on every object and list the program makes, so it is for the
    /// runtime an editor reads from and not for the one a game runs on.
    pub fn with_source_map(mut self) -> Self {
        self.core.sources = Some(source_map::SourceMap::new());
        self.core.cache.clear();
        self
    }

    /// Programs parsed ahead of their run. Without effect in a runtime with a source map, which needs to know more of a
    /// text than they do.
    pub fn with_parsed(mut self, parsed: Parsed) -> Self {
        if self.core.sources.is_none() {
            self.core.cache.extend(parsed.0);
        }
        self
    }

    /// Where `print` writes, a line at a time. Without it `print` only returns the line.
    pub fn with_output(mut self, output: impl FnMut(&str) + 'static) -> Self {
        self.core.output = Some(Box::new(output));
        self
    }

    /// A flag that stops the program with an error when set, checked at every call and every turn of a loop.
    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.core.cancel = Some(cancel);
        self
    }

    /// Everything the program declared at its top level, in the order it did.
    pub fn globals(&self) -> Vec<(String, Value)> {
        self.core.globals()
    }

    /// One thing the program declared at its top level.
    pub fn get(&self, name: &str) -> Option<Value> {
        let value = value::lookup(&self.core.user, name)?;
        Some(self.core.export(&value))
    }

    /// [`get`](Runtime::get) that keeps host values as they are: a thing of the host's the program holds comes back
    /// as the [`HostRef`] it was made with.
    pub fn get_live(&self, name: &str) -> Option<HostData> {
        let value = value::lookup(&self.core.user, name)?;
        Some(self.core.export_live(&value))
    }

    /// [`define_function`](Runtime::define_function) for a function that takes and returns live values: the host
    /// values among its arguments arrive as [`HostRef`]s, and it can return one.
    pub fn define_live_function<F>(&mut self, name: &str, function: F)
    where
        F: FnMut(&[HostData]) -> Result<HostData, String> + 'static,
    {
        let native = self
            .core
            .native(name, interp::NativeFn::Live(Box::new(function)));
        self.define_builtin(name, native);
    }

    /// Makes `function` something every script can call by `name`, as it can `print`: `define_function("now", ...)`
    /// and `now()`. It sits with the library, so [`globals`](Runtime::globals) doesn't list it and `reset()` leaves
    /// it. What it returns is a plain [`Value`] and what it errors with is the text of the error the script gets.
    /// Defining a name again replaces what was there, a library function too.
    pub fn define_function<F>(&mut self, name: &str, function: F)
    where
        F: FnMut(&[Value]) -> Result<Value, String> + 'static,
    {
        let native = self
            .core
            .native(name, interp::NativeFn::Plain(Box::new(function)));
        self.define_builtin(name, native);
    }

    /// Makes `object` something every script can use by `name`, as C#'s `DeclareSystem("fight", Natives.Object(...))`
    /// does: a constant of the library, so a script can't assign over it. See [`HostObject`].
    pub fn define_object(&mut self, name: &str, object: HostObject) {
        let value = self.core.host_object(name, object);
        self.define_builtin(name, value);
    }

    /// A value of the host's own that scripts read and write by `name` (`define_property("volume", get, set)`),
    /// the top-level counterpart of [`HostObject::property_mut`].
    pub fn define_property<G, S>(&mut self, name: &str, get: G, set: S)
    where
        G: FnMut() -> Result<Value, String> + 'static,
        S: FnMut(&Value) -> Result<(), String> + 'static,
    {
        let prop = value::V::Prop(std::rc::Rc::new(value::Prop::new(
            name,
            Box::new(get),
            Some(Box::new(set)),
        )));
        // Not a constant, assigning to it is how a script changes the host's value
        let mut vars = self.core.builtins.vars.borrow_mut();
        vars.insert(
            name,
            value::Slot {
                value: prop,
                constant: false,
            },
        );
    }

    /// Makes a thing of the host's something every script can use by `name`, a constant of the library. See
    /// [`HostValue`].
    pub fn define_host(&mut self, name: &str, host: HostRef) {
        self.define_builtin(name, value::V::Host(host));
    }

    /// Makes `value` something every script can read by `name`, a constant of the host (`screen_width`) that
    /// belongs to the library as [`define_function`](Runtime::define_function)'s do. A copy: the script's changes to
    /// it (a list pushed to) don't reach back.
    pub fn define_value(&mut self, name: &str, value: &Value) {
        let imported = value::from_public(value, &self.core.builtins);
        self.define_builtin(name, imported);
    }

    fn define_builtin(&mut self, name: &str, value: value::V) {
        let mut vars = self.core.builtins.vars.borrow_mut();
        vars.insert(
            name,
            value::Slot {
                value,
                constant: true,
            },
        );
    }

    /// Runs source text and says whether it worked and what its last value came to as text (what `text()` makes of
    /// it), or what went wrong, line and all. The C# `Evaluate`, for a console that prints either.
    pub fn evaluate<F>(&mut self, source: &str, host: F) -> (bool, String)
    where
        F: FnMut(&str, &[Value]) -> Result<Value, String>,
    {
        match self.run(source, host) {
            Ok(value) => {
                let imported = value::from_public(&value, &self.core.user);
                (true, value::text_of(&imported))
            }
            Err(error) => (false, error.to_string()),
        }
    }

    /// Everything the program declared as source that declares it again when it is run, what can be written of it:
    /// functions and the host's properties are left out, a number that isn't finite too. The C# `ToText`, what a
    /// program that keeps its settings writes to a file.
    pub fn to_text(&self) -> String {
        self.core.user_text()
    }

    /// Whether a name is defined (`#define`, [`define`](Runtime::define)), as `defined("name")` asks it.
    pub fn is_defined(&self, name: &str) -> bool {
        self.core.defines.contains_key(name)
    }

    /// What is defined, by name, with the value it was given (empty for a name without one).
    pub fn defines(&self) -> &BTreeMap<String, String> {
        &self.core.defines
    }

    /// Forgets everything the program declared, as the script function `reset()` does. The defines stay, and a
    /// function handed out earlier can still be called.
    pub fn reset(&mut self) {
        self.core.reset_user();
    }

    /// Where a top-level name was declared, in a runtime made [`with_source_map`](Runtime::with_source_map).
    pub fn declaration(&self, name: &str) -> Option<SourceLocation> {
        let place = self.core.sources.as_ref()?.declaration(name)?;
        Some((**place).clone())
    }

    /// Where the thing at the end of `path` in a top-level name was written: `locate("window", &[Step::Key("size".into())])`
    /// for the `size` of `let window = { size: ... }`. An empty path is [`declaration`](Runtime::declaration).
    pub fn locate(&self, name: &str, path: &[Step]) -> Option<SourceLocation> {
        if path.is_empty() {
            return self.declaration(name);
        }
        let root = value::lookup(&self.core.user, name)?;
        let place = self.core.sources.as_ref()?.locate(&root, path)?;
        Some((*place).clone())
    }

    /// What the last [`run`](Runtime::run) went wrong on, with the file (an include's, where it was in one) and
    /// how long the token is that an editor should underline. `None` when it went right, or after a call.
    pub fn last_diagnostic(&self) -> Option<Diagnostic> {
        self.core.diagnostic.clone()
    }

    /// Declares (or, when it is declared already and not a constant, changes) a top-level variable.
    pub fn set(&mut self, name: &str, value: &Value) -> Result<(), Error> {
        let imported = value::from_public(value, &self.core.user);
        let user = self.core.user.clone();
        let result = if user.vars.borrow().contains_key(name) {
            value::assign(&user, name, imported).map(|_| ())
        } else {
            value::declare(&user, name, imported, false)
        };
        result
    }

    /// Runs source text in this program's scope. The value is the last thing it did (what a `return` at the top
    /// returned, or the value of the last statement).
    pub fn run<F>(&mut self, source: &str, mut host: F) -> Result<Value, Error>
    where
        F: FnMut(&str, &[Value]) -> Result<Value, String>,
    {
        let result = self.execute(source, Host::Plain(&mut host), None)?;
        Ok(self.core.export(&result))
    }

    /// [`run`](Runtime::run) for a host callback that takes live values: the host values among a call's arguments
    /// arrive as the [`HostRef`]s they are (a list or an object with one in it as [`HostData::List`] and
    /// [`HostData::Object`]), and the callback can return them. What the script ends with is a [`HostData`] too,
    /// a script that ends with a host value gives it back.
    pub fn run_live<F>(&mut self, source: &str, mut host: F) -> Result<HostData, Error>
    where
        F: FnMut(&str, &[HostData]) -> Result<HostData, String>,
    {
        let result = self.execute(source, Host::Live(&mut host), None)?;
        Ok(self.core.export_live(&result))
    }

    /// [`run_live`](Runtime::run_live) with `resolver` to read the files `include` asks for.
    pub fn run_live_with_resolver<F, R>(
        &mut self,
        source: &str,
        mut host: F,
        mut resolver: R,
    ) -> Result<HostData, Error>
    where
        F: FnMut(&str, &[HostData]) -> Result<HostData, String>,
        R: FnMut(&str) -> Result<String, String>,
    {
        let result = self.execute(source, Host::Live(&mut host), Some(&mut resolver))?;
        Ok(self.core.export_live(&result))
    }

    /// As [`run`](Runtime::run), with `resolver` to read the files `include` asks for.
    pub fn run_with_resolver<F, R>(
        &mut self,
        source: &str,
        mut host: F,
        mut resolver: R,
    ) -> Result<Value, Error>
    where
        F: FnMut(&str, &[Value]) -> Result<Value, String>,
        R: FnMut(&str) -> Result<String, String>,
    {
        let result = self.execute(source, Host::Plain(&mut host), Some(&mut resolver))?;
        Ok(self.core.export(&result))
    }

    /// Calls a function this runtime handed out (a [`Value::Function`] with a handle), or a library function.
    /// `host` answers the calls the function makes to the host, as it does for [`run`](Runtime::run).
    pub fn call<F>(&mut self, function: &Value, args: &[Value], mut host: F) -> Result<Value, Error>
    where
        F: FnMut(&str, &[Value]) -> Result<Value, String>,
    {
        let args: Vec<value::V> = args
            .iter()
            .map(|a| value::from_public(a, &self.core.user))
            .collect();
        let result = self.call_with(function, args, Host::Plain(&mut host))?;
        Ok(self.core.export(&result))
    }

    /// [`call`](Runtime::call) with live arguments and a live host callback, see [`run_live`](Runtime::run_live):
    /// `call_live(&on_pressed, &[HostData::Host(button)], ..)` hands the function the host value itself.
    pub fn call_live<F>(
        &mut self,
        function: &Value,
        args: &[HostData],
        mut host: F,
    ) -> Result<HostData, Error>
    where
        F: FnMut(&str, &[HostData]) -> Result<HostData, String>,
    {
        let args: Vec<value::V> = args
            .iter()
            .map(|a| value::import_live(a, &self.core.user))
            .collect();
        let result = self.call_with(function, args, Host::Live(&mut host))?;
        Ok(self.core.export_live(&result))
    }

    fn call_with(
        &mut self,
        function: &Value,
        args: Vec<value::V>,
        mut host: Host,
    ) -> Result<value::V, Error> {
        let Value::Function(f) = function else {
            return Err(Error::new("That isn't a function.", 0, 0));
        };
        let Some(closure) = f.handle.as_ref().and_then(|handle| self.core.closure_for(handle)) else {
            return Err(Error::new(
                format!(
                    "'{}' can't be called, it didn't come out of this runtime.",
                    f.name.as_deref().unwrap_or("func")
                ),
                0,
                0,
            ));
        };
        let mut interp = interp::Interp::new(&mut self.core, host.reborrow(), None);
        interp.call_value(&value::V::Func(closure), args)
    }

    /// Calls a function the program declared at its top level.
    pub fn call_global<F>(&mut self, name: &str, args: &[Value], host: F) -> Result<Value, Error>
    where
        F: FnMut(&str, &[Value]) -> Result<Value, String>,
    {
        match self.get(name) {
            Some(function @ Value::Function(_)) => self.call(&function, args, host),
            Some(other) => Err(Error::new(
                format!("'{name}' is {}, not a function.", writer_type(&other)),
                0,
                0,
            )),
            None => Err(Error::new(format!("There is no '{name}' to call."), 0, 0)),
        }
    }

    fn execute(
        &mut self,
        source: &str,
        host: Host,
        resolver: Option<Resolver>,
    ) -> Result<value::V, Error> {
        self.core.diagnostic = None;
        self.core.diag_site = None;
        let mut text = source.to_string();
        let result = self.execute_text(source, host, resolver, &mut text);
        if let Err(error) = &result {
            self.core.diagnostic = Some(self.diagnose(error, text));
        }
        result
    }

    /// The diagnostic for an error, measured in the text of the file it was in.
    fn diagnose(&mut self, error: &Error, text: String) -> Diagnostic {
        let (file, text) = match self.core.diag_site.take() {
            Some((file, text)) => (file, text),
            None => (self.core.source_name.clone(), text),
        };
        source_map::diagnostic_of(error, file, &text)
    }

    fn execute_text(
        &mut self,
        source: &str,
        mut host: Host,
        resolver: Option<Resolver>,
        text: &mut String,
    ) -> Result<value::V, Error> {
        let mut defines = self.core.defines.clone();
        let processed = preprocess::process(source, &mut defines)?;
        let options = parser::ParseOptions {
            track: self.core.sources.is_some(),
            stack_budget: self.core.stack_budget,
        };
        let program = match self.core.cache.get(&processed) {
            Some(program) => Ok(program.clone()),
            None => parser::parse_program(&processed, options).map(Arc::new),
        };
        *text = processed;
        let program = program?;
        self.core.defines = defines;
        let user = self.core.user.clone();
        let resolver: Option<interp::ResolverFn<'_>> = match resolver {
            Some(r) => Some(r),
            None => None,
        };
        let mut interp = interp::Interp::new(&mut self.core, host.reborrow(), resolver);
        interp.run_program(&program, &user)
    }
}

fn writer_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a text",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
        Value::Vector(_) => "a vector",
        Value::Measure(..) => "a number with a unit",
        Value::Function(_) => "a function",
    }
}

/// Reads a HIDL data document or source and returns its value: what the last statement came to (a `let` is the
/// value it declared). Nothing can call the host from here.
pub fn parse(source: &str) -> Result<Value, Error> {
    Runtime::new().run(source, |name, _| {
        Err(format!("no host available in parse() for '{name}'"))
    })
}

/// [`parse`], under the name data readers know it by.
pub fn parse_value(source: &str) -> Result<Value, Error> {
    parse(source)
}

/// Runs a script with a host callback for the names it never declared (`compositor.label`), and returns what it
/// declared at its top level, in order.
pub fn run_with_host<F>(source: &str, host: F) -> Result<Vec<(String, Value)>, Error>
where
    F: FnMut(&str, &[Value]) -> Result<Value, String>,
{
    let mut runtime = Runtime::new();
    runtime.run(source, host)?;
    Ok(runtime.globals())
}

/// [`run_with_host`] with a virtual file system for `include`: `resolver(path)` returns the text of the file, `path`
/// being relative to the including file where there is one.
pub fn run_with_host_and_resolver<F, R>(
    source: &str,
    host: F,
    resolver: R,
) -> Result<Vec<(String, Value)>, Error>
where
    F: FnMut(&str, &[Value]) -> Result<Value, String>,
    R: FnMut(&str) -> Result<String, String>,
{
    let mut runtime = Runtime::new();
    runtime.run_with_resolver(source, host, resolver)?;
    Ok(runtime.globals())
}

/// What a program defines (`#define`), read without running any of it and with nothing defined by anybody else,
/// for an editor that wants to know what a file is. A directive that makes no sense ends the reading, what was
/// defined before it still counts.
pub fn read_defines(source: &str) -> BTreeMap<String, String> {
    let mut defines = BTreeMap::new();
    let _ = preprocess::process(source, &mut defines);
    defines
}

/// The name a layout file defines (`#define layout`).
pub const LAYOUT_DEFINE: &str = "layout";

/// Whether a program says it is a layout, read without running it.
pub fn is_layout(source: &str) -> bool {
    read_defines(source).contains_key(LAYOUT_DEFINE)
}

/// Parses a program and goes on after every mistake, for an editor: the statements that did parse and every mistake
/// (up to fifty), each with the length of the token to underline. A text that can't be read at all (a string never
/// closed) is the one mistake. Directives are applied first, with nothing defined but what the program defines.
pub fn parse_all(source: &str) -> (Vec<Stmt>, Vec<Diagnostic>) {
    let mut defines = BTreeMap::new();
    let processed = match preprocess::process(source, &mut defines) {
        Ok(processed) => processed,
        Err(error) => {
            return (
                Vec::new(),
                vec![source_map::diagnostic_of(&error, None, source)],
            );
        }
    };
    let (program, errors) = parser::parse_program_all(
        &processed,
        parser::ParseOptions {
            track: false,
            stack_budget: stack::DEFAULT_STACK_BUDGET,
        },
    );
    let diagnostics = errors
        .iter()
        .map(|error| source_map::diagnostic_of(error, None, &processed))
        .collect();
    (program, diagnostics)
}

/// A value as HIDL source text.
pub fn write_value(value: &Value) -> String {
    writer::write_value(value)
}

/// Parse a complete source unit without executing it or invoking host functions.
pub fn check_syntax(source: &str) -> Result<(), Error> {
    let processed = preprocess::process(source, &mut BTreeMap::new())?;
    parser::parse_program(&processed, parser::ParseOptions::default()).map(|_| ())
}

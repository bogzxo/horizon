//! The evaluator.
//!
//! Scoping follows the C# interpreter exactly, which is not what most languages do: a function call and a turn of a
//! `for` get a scope of their own, `if`/`while` bodies do not (a `let` in one is in the scope around it), and an
//! undeclared name reads as `null` rather than failing (it is calling it or reading a member of it that fails).
//! Functions close over the scope they were made in, so a function can use a name declared after it.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use crate::{
    Error, FunctionHandle, Value,
    ast::{ArrayItem, Expr, FnDef, ObjectEntry, Pos, Site, Span, Stmt},
    host::{HostCall, HostData},
    library,
    source_map::{Place, SourceMap},
    value::*,
};

/// How many turns a `while` gets before it is taken to have run away.
pub(crate) const MAX_LOOP_TURNS: usize = 100_000_000;
/// How deep calls go before a function that calls itself is taken to never stop.
pub(crate) const MAX_CALL_DEPTH: usize = 4_096;
/// How many files deep includes go.
const MAX_INCLUDE_DEPTH: usize = 512;
const MAX_CACHED_PROGRAMS: usize = 128;

static NEXT_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);

/// As many functions or scopes as nobody minds.
const FEW: usize = 64;

/// The functions the host has handles of.
#[derive(Default)]
struct Registry {
    functions: HashMap<u64, (Rc<Closure>, FunctionHandle)>,
    /// Their numbers, by where they are.
    numbers: HashMap<*const Closure, u64>,
    next: u32,
    /// How many there are when it is time to look for those whose handles are gone.
    full: usize,
}
impl Registry {
    /// Takes out the functions whose handles nobody has any more.
    fn take_unused(&mut self) -> Vec<Rc<Closure>> {
        let unused = self.functions.extract_if(|_, (_, handle)| Arc::strong_count(&handle.0) == 1);
        let unused: Vec<_> = unused.map(|(_, (closure, _))| closure).collect();
        for closure in &unused {
            self.numbers.remove(&Rc::as_ptr(closure));
        }
        self.full = (self.functions.len() * 2).max(FEW);
        unused
    }
}

/// What lives as long as a runtime does.
pub(crate) struct Core {
    pub id: u64,
    pub builtins: Env,
    pub user: Env,
    pub defines: BTreeMap<String, String>,
    pub cache: HashMap<String, Arc<Vec<Stmt>>>,
    registry: RefCell<Registry>,
    /// The scopes that functions held on to when they had run.
    kept: Vec<std::rc::Weak<Scope>>,
    /// How many there are when it is time to look for those that nothing outside holds.
    kept_full: usize,
    pub rng: u64,
    pub cancel: Option<Arc<AtomicBool>>,
    pub output: Option<Box<dyn FnMut(&str)>>,
    pub source_name: Option<String>,
    /// How much stack a run may use, see [`crate::stack`].
    pub stack_budget: usize,
    /// Where things were written, when the runtime keeps that.
    pub sources: Option<SourceMap>,
    /// The file (and its text) the last error came out of, when that was an include.
    pub diag_site: Option<(Option<String>, String)>,
    pub diagnostic: Option<crate::Diagnostic>,
    /// The functions the host defined, `None` while one is running.
    pub handle_properties: bool,
    pub natives: Vec<Option<NativeFn>>,
}

impl Core {
    pub fn new(defines: BTreeMap<String, String>) -> Core {
        use std::hash::{BuildHasher, Hasher};
        let builtins = new_scope(None);
        library::install(&builtins);
        let user = new_scope(Some(&builtins));
        let seed = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        Core {
            id: NEXT_RUNTIME_ID.fetch_add(1, Ordering::Relaxed),
            builtins,
            user,
            defines,
            cache: HashMap::new(),
            registry: RefCell::default(),
            kept: Vec::new(),
            kept_full: FEW,
            rng: seed | 1,
            cancel: None,
            output: None,
            source_name: None,
            stack_budget: crate::stack::DEFAULT_STACK_BUDGET,
            sources: None,
            diag_site: None,
            diagnostic: None,
            handle_properties: false,
            natives: Vec::new(),
        }
    }

    /// Forgets what the program declared. What was handed out before (a function with a handle) still works, it keeps
    /// the scope it closed over.
    pub fn reset_user(&mut self) {
        // Taken out first, what it held is let go of once the scope isn't borrowed
        if let Some(sources) = self.sources.as_mut() {
            sources.clear();
        }
        let gone = self.user.vars.borrow_mut().take_values();
        drop(gone);
    }

    /// A scope has run. It is emptied if nothing needs it, and otherwise looked at again later.
    fn leave(&mut self, scope: &Env) {
        if !let_go(scope) {
            return;
        }
        self.kept.push(Rc::downgrade(scope));
        if self.kept.len() >= self.kept_full {
            // They may hold each other
            crate::rings::let_go_together(self.kept.iter().filter_map(std::rc::Weak::upgrade).collect());
            self.kept.retain(|kept| kept.strong_count() > 0);
            self.kept_full = (self.kept.len() * 2).max(FEW);
        }
    }

    /// The handle a function is called by from the host later. The same function gets the same one for as long as the
    /// host has it.
    pub fn register(&self, closure: &Rc<Closure>) -> FunctionHandle {
        let mut registry = self.registry.borrow_mut();
        let known = registry.numbers.get(&Rc::as_ptr(closure)).copied();
        if let Some((_, handle)) = known.and_then(|number| registry.functions.get(&number)) {
            return handle.clone();
        }
        let unused = match registry.functions.len() >= registry.full {
            true => registry.take_unused(),
            false => Vec::new(),
        };
        let number = (self.id << 32) | u64::from(registry.next);
        registry.next = registry.next.wrapping_add(1);
        let handle = FunctionHandle(Arc::new(number));
        registry.numbers.insert(Rc::as_ptr(closure), number);
        registry.functions.insert(number, (closure.clone(), handle.clone()));
        // What they held is let go of once the registry isn't borrowed
        drop(registry);
        drop(unused);
        handle
    }

    pub fn export(&self, v: &V) -> Value {
        to_public(v, Some(&mut |c| self.register(c)))
    }

    /// [`export`](Core::export) that keeps the host values as they are.
    pub fn export_live(&self, v: &V) -> HostData {
        self.export_live_at(v, 0)
    }

    fn export_live_at(&self, v: &V, depth: usize) -> HostData {
        if depth > 64 {
            return HostData::Value(Value::Null);
        }
        match v {
            V::Host(host) => HostData::Host(host.clone()),
            V::List(items) => {
                let items: Vec<HostData> = items
                    .borrow()
                    .iter()
                    .map(|item| self.export_live_at(item, depth + 1))
                    .collect();
                if items.iter().all(|item| matches!(item, HostData::Value(_))) {
                    HostData::Value(Value::Array(
                        items.into_iter().map(HostData::plain).collect(),
                    ))
                } else {
                    HostData::List(items)
                }
            }
            V::Obj(map) => {
                let entries: Vec<(String, HostData)> = map
                    .borrow()
                    .iter()
                    .map(|(key, item)| (key.to_string(), self.export_live_at(item, depth + 1)))
                    .collect();
                if entries
                    .iter()
                    .all(|(_, item)| matches!(item, HostData::Value(_)))
                {
                    HostData::Value(Value::Object(
                        entries
                            .into_iter()
                            .map(|(key, item)| (key, item.plain()))
                            .collect(),
                    ))
                } else {
                    HostData::Object(entries)
                }
            }
            other => HostData::Value(self.export(other)),
        }
    }

    /// Everything the program declared as source that declares it again when it is run (C# `ToText`, the
    /// `HIDLWriter` over the user scope): functions, the host's properties, names that are not names and numbers that
    /// are not finite are left out, a short list is on a line. What `Runtime::to_text` and a script's `to_text()` give.
    pub fn user_text(&self) -> String {
        let mut text = String::new();
        for (name, v, constant) in self.declarations() {
            if v.is_function() || !crate::writer::is_identifier(&name) {
                continue;
            }
            let value = self.export(&v);
            if matches!(value, Value::Number(n) if !n.is_finite()) {
                continue;
            }
            let Some(written) = crate::write_styled(&value, false) else {
                continue;
            };
            text.push_str(if constant { "const " } else { "let " });
            text.push_str(&name);
            text.push_str(" = ");
            text.push_str(&written);
            text.push_str(";\n");
        }
        text
    }

    /// What the program declared, with whether each is a constant, the host's own properties left out.
    pub fn declarations(&self) -> Vec<(String, V, bool)> {
        self.user
            .vars
            .borrow()
            .iter()
            .filter(|(_, slot)| !matches!(slot.value, V::Prop(_)))
            .map(|(k, slot)| (k.to_string(), slot.value.clone(), slot.constant))
            .collect()
    }

    pub fn globals(&self) -> Vec<(String, Value)> {
        let entries: Vec<(String, V)> = self
            .user
            .vars
            .borrow()
            .iter()
            .map(|(k, slot)| (k.to_string(), slot.value.clone()))
            .collect();
        entries
            .into_iter()
            .map(|(k, v)| (k, self.export(&v)))
            .collect()
    }

    pub fn closure_for(&self, handle: &FunctionHandle) -> Option<Rc<Closure>> {
        let registry = self.registry.borrow();
        registry.functions.get(&handle.0).map(|(closure, _)| closure.clone())
    }

    /// The next of a stream of numbers from 0 up to 1 (xorshift, enough for a game's dice and no more).
    pub fn random(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The top scope and those that were kept hold their functions, which hold the scope.
impl Drop for Core {
    fn drop(&mut self) {
        self.reset_user();
        for scope in self.kept.drain(..).filter_map(|scope| scope.upgrade()) {
            empty(&scope);
        }
    }
}

/// A function the host defined, taking plain values or live ones.
pub(crate) enum NativeFn {
    Plain(Box<dyn FnMut(&[Value]) -> Result<Value, String>>),
    Live(Box<dyn FnMut(&[HostData]) -> Result<HostData, String>>),
}

/// What answers the calls to names a script never declared.
pub(crate) enum HostCallback<'a> {
    Plain(&'a mut dyn FnMut(&str, &[Value]) -> Result<Value, String>),
    Live(&'a mut dyn FnMut(&str, &[HostData]) -> Result<HostData, String>),
}

impl HostCallback<'_> {
    /// The same callback for a shorter time (the enum is invariant, a reference to a trait object is).
    pub fn reborrow(&mut self) -> HostCallback<'_> {
        match self {
            HostCallback::Plain(host) => HostCallback::Plain(&mut **host),
            HostCallback::Live(host) => HostCallback::Live(&mut **host),
        }
    }
}
pub(crate) type ResolverFn<'a> = &'a mut dyn FnMut(&str) -> Result<String, String>;

#[derive(Clone, Copy, PartialEq)]
enum Flow {
    None,
    Return,
    Break,
    Continue,
}

pub(crate) struct Interp<'a> {
    pub core: &'a mut Core,
    host: HostCallback<'a>,
    resolver: Option<ResolverFn<'a>>,
    depth: usize,
    stack_base: usize,
    stack_budget: usize,
    flow: Flow,
    returned: V,
    /// The files being run, innermost last, by the path their includes are resolved from.
    files: Vec<String>,
    pub defines: BTreeMap<String, String>,
}

/// Where in the source an error that doesn't know yet was.
fn place(mut error: Error, pos: Pos) -> Error {
    if error.line == 0 {
        error.line = pos.line as usize;
        error.column = pos.column as usize;
    }
    error
}

fn strip(expr: &Expr) -> &Expr {
    match expr {
        Expr::At(_, inner) => strip(inner),
        other => other,
    }
}

/// The dotted name of a chain of plain members (`compositor.label`) and the name it starts from.
fn dotted(expr: &Expr) -> Option<(String, &str)> {
    match strip(expr) {
        Expr::Ident(name) => Some((name.clone(), name)),
        Expr::Member {
            object,
            name,
            optional: false,
        } => {
            let (path, root) = dotted(object)?;
            Some((format!("{path}.{name}"), root))
        }
        _ => None,
    }
}

fn describe(expr: &Expr) -> String {
    match dotted(expr) {
        Some((path, _)) => format!("'{path}'"),
        None => "That".to_string(),
    }
}

impl<'a> Interp<'a> {
    pub fn new(
        core: &'a mut Core,
        host: HostCallback<'a>,
        resolver: Option<ResolverFn<'a>>,
    ) -> Self {
        let defines = core.defines.clone();
        let files = core.source_name.iter().cloned().collect();
        let stack_budget = core.stack_budget;
        Interp {
            core,
            stack_base: crate::stack::mark(),
            stack_budget,
            host,
            resolver,
            depth: 0,
            flow: Flow::None,
            returned: V::Null,
            files,
            defines,
        }
    }

    /// Stops a script that nests deeper than the stack has room for, with an error rather than a crash.
    #[inline]
    fn check_stack(&self) -> Res<()> {
        if crate::stack::used(self.stack_base) > self.stack_budget {
            return fail(
                "This nests too deeply to run, an expression or a block inside too many others.",
            );
        }
        Ok(())
    }

    pub fn check_cancel(&self) -> Res<()> {
        match &self.core.cancel {
            Some(flag) if flag.load(Ordering::Relaxed) => fail("Stopped before it was done."),
            _ => Ok(()),
        }
    }

    // ------------------------------------------------------------ programs

    /// Runs the statements of a file in `env`. A `return` at the top ends the file, a stray `break` means nothing.
    pub fn run_program(&mut self, program: &[Stmt], env: &Env) -> Res<V> {
        let mut last = V::Null;
        for stmt in program {
            last = self.exec(stmt, env)?;
            if self.flow == Flow::Return {
                last = std::mem::replace(&mut self.returned, V::Null);
                self.flow = Flow::None;
                break;
            }
            self.flow = Flow::None;
        }
        Ok(last)
    }

    fn exec_block(&mut self, body: &[Stmt], env: &Env) -> Res<V> {
        let mut result = V::Null;
        for stmt in body {
            result = self.exec(stmt, env)?;
            if self.flow != Flow::None {
                break;
            }
        }
        Ok(result)
    }

    fn exec(&mut self, stmt: &Stmt, env: &Env) -> Res<V> {
        self.check_stack()?;
        match stmt {
            Stmt::At(pos, inner) => self.exec(inner, env).map_err(|e| place(e, *pos)),
            Stmt::Declared(site, inner) => {
                let result = self.exec(inner, env)?;
                for (name, span) in &site.names {
                    if let Some(place) = self.place_for(site, *span)
                        && let Some(sources) = self.core.sources.as_mut()
                    {
                        sources.declare(name, place);
                    }
                }
                Ok(result)
            }
            Stmt::Let {
                name,
                value,
                constant,
            } => {
                let v = match value {
                    Some(e) => self.eval(e, env)?,
                    None => V::Null,
                };
                declare(env, name, v.clone(), *constant)?;
                Ok(v)
            }
            Stmt::Destructure {
                names,
                value,
                list,
                constant,
            } => self.destructure(names, value, *list, *constant, env),
            Stmt::ExprStmt(e) => self.eval(e, env),
            Stmt::Return(e) => {
                let v = match e {
                    Some(e) => self.eval(e, env)?,
                    None => V::Null,
                };
                self.returned = v.clone();
                self.flow = Flow::Return;
                Ok(v)
            }
            Stmt::Break => {
                self.flow = Flow::Break;
                Ok(V::Null)
            }
            Stmt::Continue => {
                self.flow = Flow::Continue;
                Ok(V::Null)
            }
            Stmt::Delete(name) => {
                let Some(owner) = resolve(env, name) else {
                    return fail(format!("There is no '{name}' to delete."));
                };
                owner.vars.borrow_mut().remove(name);
                Ok(V::Null)
            }
            Stmt::DeleteMember(target) => self.delete_member(target, env),
            Stmt::If {
                cond,
                then_body,
                else_body,
            } => self.exec_if(cond, then_body, else_body.as_deref(), env),
            Stmt::While { cond, body } => self.exec_while(cond, body, env),
            Stmt::DoWhile { body, cond } => self.exec_do_while(body, cond, env),
            Stmt::ForIn {
                key,
                var,
                source,
                body,
            } => self.exec_for(key.as_deref(), var, source, body, env),
            Stmt::Block(body) => self.exec_block(body, env),
            Stmt::FnDecl(def) => {
                let function = self.closure(def, env);
                let name = def.name.clone().unwrap_or_default();
                // Declaring a function again replaces it, which is how a file can fix up another one
                let here = resolve(env, &name).is_some_and(|owner| Rc::ptr_eq(&owner, env));
                if here {
                    assign(env, &name, function.clone())?;
                } else {
                    declare(env, &name, function.clone(), false)?;
                }
                Ok(function)
            }
        }
    }

    /// Where a name or a key a [`Site`] describes was written, in the file being run, when that is being kept track of.
    fn place_for(&self, site: &Site, name: Span) -> Option<Place> {
        let sources = self.core.sources.as_ref()?;
        Some(sources.place(self.files.last().map(String::as_str), name, site))
    }

    fn closure(&self, def: &Arc<FnDef>, env: &Env) -> V {
        V::Func(Rc::new(Closure {
            def: def.clone(),
            env: env.clone(),
        }))
    }

    #[inline(never)]
    fn destructure(
        &mut self,
        names: &[String],
        value: &Expr,
        list: bool,
        constant: bool,
        env: &Env,
    ) -> Res<V> {
        let source = self.eval(value, env)?;
        if list {
            let items: Vec<V> = match &source {
                V::List(items) => items.borrow().0.clone(),
                V::Vec(v) => v.as_slice().iter().map(|n| V::Num(f64::from(*n))).collect(),
                other => {
                    return fail(format!(
                        "Only a list or a vector can be taken apart with [ ], not {}.",
                        type_name(other)
                    ));
                }
            };
            for (i, name) in names.iter().enumerate() {
                declare(
                    env,
                    name,
                    items.get(i).cloned().unwrap_or(V::Null),
                    constant,
                )?;
            }
        } else {
            match &source {
                V::Obj(map) => {
                    for name in names {
                        let item = map.borrow().get(name).cloned().unwrap_or(V::Null);
                        declare(env, name, item, constant)?;
                    }
                }
                V::Host(host) => {
                    for name in names {
                        let member = host
                            .try_borrow_mut()
                            .map_err(|_| Error::new("That host value is busy.", 0, 0))?
                            .get(name);
                        let item = self.core.host_member(member, name, &self.core.user);
                        declare(env, name, item, constant)?;
                    }
                }
                other => {
                    return fail(format!(
                        "Only an object can be taken apart with {{ }}, not {}.",
                        type_name(other)
                    ));
                }
            }
        }
        Ok(source)
    }

    // ------------------------------------------------------------ branching and loops

    fn exec_if(
        &mut self,
        cond: &Expr,
        then_body: &[Stmt],
        else_body: Option<&[Stmt]>,
        env: &Env,
    ) -> Res<V> {
        if is_truthy(&self.eval(cond, env)?) {
            self.exec_block(then_body, env)
        } else if let Some(body) = else_body {
            self.exec_block(body, env)
        } else {
            Ok(V::Null)
        }
    }

    /// Whether the loop ends here, after a turn: a `break` or a `return` does, a `continue` is done with.
    fn leave_loop(&mut self) -> Res<bool> {
        self.check_cancel()?;
        Ok(match self.flow {
            Flow::Continue => {
                self.flow = Flow::None;
                false
            }
            Flow::Break => {
                self.flow = Flow::None;
                true
            }
            Flow::Return => true,
            Flow::None => false,
        })
    }

    fn exec_while(&mut self, cond: &Expr, body: &[Stmt], env: &Env) -> Res<V> {
        let mut result = V::Null;
        let mut turn = 0;
        while is_truthy(&self.eval(cond, env)?) {
            if turn >= MAX_LOOP_TURNS {
                return fail(format!(
                    "A while loop ran {MAX_LOOP_TURNS} times and showed no sign of stopping."
                ));
            }
            turn += 1;
            result = self.exec_block(body, env)?;
            if self.leave_loop()? {
                break;
            }
        }
        Ok(result)
    }

    fn exec_do_while(&mut self, body: &[Stmt], cond: &Expr, env: &Env) -> Res<V> {
        let mut turn = 0;
        loop {
            if turn >= MAX_LOOP_TURNS {
                return fail(format!(
                    "A do while loop ran {MAX_LOOP_TURNS} times and showed no sign of stopping."
                ));
            }
            turn += 1;
            let result = self.exec_block(body, env)?;
            if self.leave_loop()? || !is_truthy(&self.eval(cond, env)?) {
                return Ok(result);
            }
        }
    }

    #[inline(never)]
    fn exec_for(
        &mut self,
        key: Option<&str>,
        var: &str,
        source: &Expr,
        body: &[Stmt],
        env: &Env,
    ) -> Res<V> {
        let source = self.eval(source, env)?;
        // What is walked is worked out first, so the loop can change the list it walks without tripping over itself
        let pairs: Vec<(V, V)> = match &source {
            V::List(items) => items
                .borrow()
                .iter()
                .enumerate()
                .map(|(i, item)| (V::Num(i as f64), item.clone()))
                .collect(),
            V::Obj(map) => map
                .borrow()
                .iter()
                .map(|(k, item)| (V::text(k), item.clone()))
                .collect(),
            V::Str(text) => text
                .chars()
                .enumerate()
                .map(|(i, c)| (V::Num(i as f64), V::text(c.to_string())))
                .collect(),
            V::Num(n) if *n > 50_000_000.0 => {
                return fail(format!(
                    "A for loop can count to 50000000 at the most, not {}.",
                    fmt_num(*n)
                ));
            }
            V::Num(n) => (0..(*n as i64).max(0))
                .map(|i| (V::Num(i as f64), V::Num(i as f64)))
                .collect(),
            other => {
                return fail(format!(
                    "A for loop can walk a list, an object, a text or a number, not {}.",
                    type_name(other)
                ));
            }
        };
        // What a host object's properties are now, not the properties
        let pairs = if pairs.iter().any(|(_, v)| matches!(v, V::Prop(_))) {
            let mut live_pairs = Vec::with_capacity(pairs.len());
            for (k, v) in pairs {
                live_pairs.push((k, live(v, &self.core.user)?));
            }
            live_pairs
        } else {
            pairs
        };
        // for (x in object) walks the keys, for (x in 5) is 0 to 4
        let first_is_key = key.is_none() && matches!(source, V::Obj(_) | V::Num(_));
        let mut result = V::Null;
        for (index, item) in pairs {
            // Every turn gets a scope of its own, so a function made in the loop keeps the value of its turn
            let scope = new_scope(Some(env));
            if let Some(key) = key {
                declare(&scope, key, index, false)?;
                declare(&scope, var, item, false)?;
            } else if first_is_key {
                declare(&scope, var, index, false)?;
            } else {
                declare(&scope, var, item, false)?;
            }
            let turn = self.exec_block(body, &scope);
            self.core.leave(&scope);
            result = turn?;
            if self.leave_loop()? {
                break;
            }
        }
        Ok(result)
    }

    // ------------------------------------------------------------ expressions

    pub fn eval(&mut self, expr: &Expr, env: &Env) -> Res<V> {
        if !matches!(
            expr,
            Expr::Null | Expr::Bool(_) | Expr::Number(_) | Expr::String(_) | Expr::Ident(_)
        ) {
            self.check_stack()?;
        }
        match expr {
            Expr::At(pos, inner) => self.eval(inner, env).map_err(|e| place(e, *pos)),
            Expr::Null => Ok(V::Null),
            Expr::Bool(b) => Ok(V::Bool(*b)),
            Expr::Number(n) => Ok(V::Num(*n)),
            Expr::String(s) => Ok(V::text(s)),
            Expr::Ident(name) => live(lookup(env, name).unwrap_or(V::Null), &self.core.user),
            Expr::Template(parts, holes) => {
                let mut text = String::new();
                for (i, hole) in holes.iter().enumerate() {
                    text.push_str(&parts[i]);
                    text.push_str(&text_of(&self.eval(hole, env)?));
                }
                text.push_str(parts.last().map_or("", String::as_str));
                Ok(V::text(text))
            }
            Expr::Object(entries) => self.eval_object(entries, env),
            Expr::Array(items) => self.eval_array(items, env),
            Expr::Vector(components) => self.eval_vector(components, env),
            Expr::Call { callee, args } => self.eval_call(callee, args, false, env),
            Expr::OptionalCall { callee, args } => self.eval_call(callee, args, true, env),
            Expr::Member {
                object,
                name,
                optional,
            } => {
                let target = self.eval(object, env)?;
                self.member_of(&target, &V::text(name), *optional, object, env)
            }
            Expr::Index { object, index } | Expr::OptionalIndex { object, index } => {
                let optional = matches!(expr, Expr::OptionalIndex { .. });
                let target = self.eval(object, env)?;
                let key = self.eval(index, env)?;
                self.member_of(&target, &key, optional, object, env)
            }
            Expr::Unary { op, expr } => {
                let operand = self.eval(expr, env)?;
                match op.as_str() {
                    "!" => Ok(V::Bool(!is_truthy(&operand))),
                    "-" => match operand {
                        V::Num(n) => Ok(V::Num(-n)),
                        V::Vec(v) => Ok(V::Vec(v.map(|x| -x))),
                        other => fail(format!("{} can't be negated.", type_name(&other))),
                    },
                    "+" => Ok(operand),
                    other => fail(format!("'{other}' can't be put in front of a value.")),
                }
            }
            Expr::Binary { op, left, right } => self.eval_binary(op, left, right, env),
            Expr::Assign { target, op, value } => {
                let mut v = self.eval(value, env)?;
                if op != "=" {
                    let current = self.eval(target, env)?;
                    v = operate(&op[..op.len() - 1], &current, &v)?;
                }
                self.assign_to(target, v, env)
            }
            Expr::Conditional {
                cond,
                then,
                otherwise,
            } => {
                if is_truthy(&self.eval(cond, env)?) {
                    self.eval(then, env)
                } else {
                    self.eval(otherwise, env)
                }
            }
            Expr::IfExpr {
                cond,
                then_body,
                else_body,
            } => self.exec_if(cond, then_body, else_body.as_deref(), env),
            Expr::Block(body) => self.exec_block(body, env),
            Expr::Loop(stmt) => self.exec(stmt, env),
            Expr::Fn(def) => Ok(self.closure(def, env)),
        }
    }

    #[inline(never)]
    fn eval_object(&mut self, entries: &[ObjectEntry], env: &Env) -> Res<V> {
        let mut map = Map::new();
        let tracking = self.core.sources.is_some();
        let mut places: HashMap<String, Place> = HashMap::new();
        for entry in entries {
            let (site, entry) = match entry {
                ObjectEntry::Sited(site, inner) => (Some(&**site), &**inner),
                other => (None, other),
            };
            match entry {
                ObjectEntry::Sited(..) => {}
                ObjectEntry::Prop { key, value } => {
                    let v = self.eval(value, env)?;
                    map.insert(key, v);
                    if tracking {
                        places.remove(key);
                        if let Some(site) = site
                            && let Some((_, span)) = site.names.first()
                            && let Some(place) = self.place_for(site, *span)
                        {
                            places.insert(key.clone(), place);
                        }
                    }
                }
                ObjectEntry::Computed { key, value } => {
                    let key = text_of(&self.eval(key, env)?);
                    let v = self.eval(value, env)?;
                    map.insert(&key, v);
                    if tracking {
                        places.remove(&key);
                    }
                }
                ObjectEntry::Spread(source) => match self.eval(source, env)? {
                    V::Obj(other) => {
                        let carried = self
                            .core
                            .sources
                            .as_ref()
                            .and_then(|sources| sources.object_places(&other));
                        for (k, v) in other.borrow().iter() {
                            map.insert(k, live(v.clone(), &self.core.user)?);
                            if tracking {
                                match carried.and_then(|c| c.get(k)) {
                                    Some(place) => {
                                        places.insert(k.to_string(), place.clone());
                                    }
                                    None => {
                                        places.remove(k);
                                    }
                                }
                            }
                        }
                    }
                    other => {
                        return fail(format!(
                            "Only an object can be spread into an object, not {}.",
                            type_name(&other)
                        ));
                    }
                },
            }
        }
        let object = V::obj(map);
        if let (true, V::Obj(rc), Some(sources)) = (tracking, &object, self.core.sources.as_mut()) {
            sources.record_object(rc, places);
        }
        Ok(object)
    }

    #[inline(never)]
    fn eval_array(&mut self, items: &[ArrayItem], env: &Env) -> Res<V> {
        let mut out = Vec::with_capacity(items.len());
        let tracking = self.core.sources.is_some();
        let mut places: Vec<Option<Place>> = Vec::new();
        for item in items {
            let (site, item) = match item {
                ArrayItem::Sited(site, inner) => (Some(&**site), &**inner),
                other => (None, other),
            };
            match item {
                ArrayItem::Sited(..) => {}
                ArrayItem::Expr(e) => {
                    out.push(self.eval(e, env)?);
                    if tracking {
                        places.push(site.and_then(|site| {
                            let (_, span) = site.names.first()?;
                            self.place_for(site, *span)
                        }));
                    }
                }
                ArrayItem::Spread(e) => match self.eval(e, env)? {
                    V::List(other) => {
                        let before = out.len();
                        out.extend(other.borrow().iter().cloned());
                        if tracking {
                            let carried = self
                                .core
                                .sources
                                .as_ref()
                                .and_then(|sources| sources.list_places(&other));
                            for n in 0..out.len() - before {
                                places.push(carried.and_then(|c| c.get(n).cloned()).flatten());
                            }
                        }
                    }
                    other => {
                        return fail(format!(
                            "Only a list can be spread into a list, not {}.",
                            type_name(&other)
                        ));
                    }
                },
            }
        }
        let list = V::list(out);
        if let (true, V::List(rc), Some(sources)) = (tracking, &list, self.core.sources.as_mut()) {
            sources.record_list(rc, places);
        }
        Ok(list)
    }

    #[inline(never)]
    fn eval_vector(&mut self, components: &[Expr], env: &Env) -> Res<V> {
        let mut values: Vec<f32> = Vec::with_capacity(4);
        for component in components {
            match self.eval(component, env)? {
                V::Vec(v) => values.extend_from_slice(v.as_slice()),
                V::Num(n) => values.push(n as f32),
                other => return fail(format!("vec takes numbers, not {}.", type_name(&other))),
            }
            if values.len() > 4 {
                return fail("vec takes 4 numbers at the most.");
            }
        }
        // One number is a square vector, vec(8) is vec(8, 8)
        if values.len() == 1 {
            values.push(values[0]);
        }
        match VecN::from_slice(&values) {
            Some(v) => Ok(V::Vec(v)),
            None => fail(format!(
                "A vector has 2, 3 or 4 numbers, not {}.",
                values.len()
            )),
        }
    }

    fn eval_binary(&mut self, op: &str, left: &Expr, right: &Expr, env: &Env) -> Res<V> {
        match op {
            "??" => {
                let l = self.eval(left, env)?;
                if matches!(l, V::Null) {
                    self.eval(right, env)
                } else {
                    Ok(l)
                }
            }
            "&&" => {
                let l = self.eval(left, env)?;
                if is_truthy(&l) {
                    self.eval(right, env)
                } else {
                    Ok(l)
                }
            }
            "||" => {
                let l = self.eval(left, env)?;
                if is_truthy(&l) {
                    Ok(l)
                } else {
                    self.eval(right, env)
                }
            }
            "in" => {
                let item = self.eval(left, env)?;
                let container = self.eval(right, env)?;
                Ok(V::Bool(contains(&container, &item)?))
            }
            _ => {
                let l = self.eval(left, env)?;
                let r = self.eval(right, env)?;
                operate(op, &l, &r)
            }
        }
    }

    // ------------------------------------------------------------ members

    fn member_of(
        &mut self,
        target: &V,
        key: &V,
        optional: bool,
        object: &Expr,
        env: &Env,
    ) -> Res<V> {
        match target {
            V::Obj(map)
                if self.core.handle_properties && map.borrow().get(crate::HANDLE_KEY).is_some() =>
            {
                self.host_call(
                    "__get_property__",
                    false,
                    &[target.clone(), key.clone()],
                    env,
                )
            }
            V::Obj(map) => {
                let found = map.borrow().get(&text_of(key)).cloned().unwrap_or(V::Null);
                live(found, &self.core.user)
            }
            V::Host(host) => {
                let name = text_of(key);
                let member = host
                    .try_borrow_mut()
                    .map_err(|_| Error::new("That host value is busy.", 0, 0))?
                    .get(&name);
                Ok(self.core.host_member(member, &name, &self.core.user))
            }
            V::List(items) => match key {
                V::Str(name) => library::list_member(target, name),
                _ => {
                    let items = items.borrow();
                    let at = index_of(key, items.len())?;
                    live(items[at].clone(), &self.core.user)
                }
            },
            V::Str(text) => match key {
                V::Str(name) => library::text_member(target, name),
                _ => {
                    let chars: Vec<char> = text.chars().collect();
                    let at = index_of(key, chars.len())?;
                    Ok(V::text(chars[at].to_string()))
                }
            },
            V::Vec(v) => {
                let name = text_of(key);
                if name == "length" {
                    let sum: f32 = v.as_slice().iter().map(|x| x * x).sum();
                    return Ok(V::Num(f64::from(sum.sqrt())));
                }
                Ok(V::Num(f64::from(v.c[component_index(&name, v.n)?])))
            }
            V::Null if optional => Ok(V::Null),
            V::Null => {
                let key = text_of(key);
                if let Expr::Ident(named) = strip(object)
                    && lookup(env, named).is_none()
                {
                    return fail(format!(
                        "There is no '{named}' to get '{key}' from, nothing of that name was declared.{}",
                        crate::suggest::nearest(
                            named,
                            visible_names(env).iter().map(String::as_str)
                        )
                    ));
                }
                fail(format!(
                    "There is nothing to get '{key}' from, the value is null. a?.b is null when a is."
                ))
            }
            _ => Ok(V::Null),
        }
    }

    fn assign_to(&mut self, target: &Expr, value: V, env: &Env) -> Res<V> {
        match strip(target) {
            Expr::Ident(name) => assign(env, name, value),
            Expr::Member { object, name, .. } => {
                self.assign_member(object, &V::text(name), value, env)
            }
            Expr::Index { object, index } => {
                let key = self.eval(index, env)?;
                self.assign_member(object, &key, value, env)
            }
            _ => fail("Only a variable, a property or an item of a list can be assigned to."),
        }
    }

    #[inline(never)]
    fn assign_member(&mut self, object: &Expr, key: &V, value: V, env: &Env) -> Res<V> {
        let target = self.eval(object, env)?;
        match &target {
            V::Obj(map)
                if self.core.handle_properties && map.borrow().get(crate::HANDLE_KEY).is_some() =>
            {
                self.host_call(
                    "__set_property__",
                    false,
                    &[target.clone(), key.clone(), value.clone()],
                    env,
                )?;
                Ok(value)
            }
            V::Host(host) => {
                let key = text_of(key);
                let live = self.core.export_live(&value);
                host.try_borrow_mut()
                    .map_err(|_| Error::new("That host value is busy.", 0, 0))?
                    .set_live(&key, &live)
                    .or_else(|message| fail(message))?;
                Ok(value)
            }
            V::Obj(map) => {
                let key = text_of(key);
                // A property of a host object takes the value where the host keeps it
                let held = map.borrow().get(&key).cloned();
                if let Some(V::Prop(prop)) = held {
                    prop.write(&self.core.export(&value))?;
                    return Ok(value);
                }
                map.borrow_mut().insert(&key, value.clone());
                Ok(value)
            }
            V::List(items) => {
                let at = index_of(key, items.borrow().len())?;
                items.borrow_mut()[at] = value.clone();
                Ok(value)
            }
            V::Vec(v) => {
                // Vectors are values, not things. The whole vector with one number changed goes back where it came from
                let V::Num(number) = value else {
                    return fail(format!(
                        "A component of a vector has to be a number, not {}.",
                        type_name(&value)
                    ));
                };
                let mut changed = *v;
                let slot = component_index(&text_of(key), v.n)?;
                changed.c[slot] = number as f32;
                if !matches!(
                    strip(object),
                    Expr::Ident(_) | Expr::Member { .. } | Expr::Index { .. }
                ) {
                    return fail(
                        "A component can only be changed on a vector that is kept somewhere.",
                    );
                }
                self.assign_to(object, V::Vec(changed), env)?;
                Ok(value)
            }
            other => fail(format!(
                "Nothing can be assigned into {}.",
                type_name(other)
            )),
        }
    }

    #[inline(never)]
    fn delete_member(&mut self, target: &Expr, env: &Env) -> Res<V> {
        let (object, key, optional) = match strip(target) {
            Expr::Member {
                object,
                name,
                optional,
            } => (object, V::text(name), *optional),
            Expr::Index { object, index } => (object, self.eval(index, env)?, false),
            _ => return fail("delete takes a variable, a key of an object or an item of a list."),
        };
        match self.eval(object, env)? {
            V::Obj(map) => {
                let key = text_of(&key);
                let removed = map.borrow_mut().remove(&key);
                Ok(removed.unwrap_or(V::Null))
            }
            V::List(items) => {
                let at = index_of(&key, items.borrow().len())?;
                Ok(items.borrow_mut().remove(at))
            }
            V::Null if optional => Ok(V::Null),
            other => fail(format!(
                "Nothing can be deleted out of {}, only a key of an object or an item of a list.",
                type_name(&other)
            )),
        }
    }

    // ------------------------------------------------------------ calls

    fn eval_call(&mut self, callee: &Expr, args: &[Expr], optional: bool, env: &Env) -> Res<V> {
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            values.push(self.eval(arg, env)?);
        }
        let inner = strip(callee);

        // A name nobody declared is the host's: `compositor.label(...)` and `label(...)` both go to it, by name
        if let Some((path, root)) = dotted(inner)
            && lookup(env, root).is_none()
        {
            return self.host_call(&path, root == path, &values, env);
        }

        let function = if let Expr::Member {
            object,
            name,
            optional: member_optional,
        } = inner
        {
            let target = self.eval(object, env)?;
            // list.push(x) and text.trim() are called as they are, nothing is made to call them with
            if matches!(target, V::List(_) | V::Str(_))
                && let Some(result) = library::try_method(self, &target, name, &values)?
            {
                return Ok(result);
            }
            self.member_of(&target, &V::text(name), *member_optional, object, env)?
        } else {
            self.eval(callee, env)?
        };

        if !function.is_function() {
            if optional && matches!(function, V::Null) {
                return Ok(V::Null);
            }
            return fail(format!(
                "{} isn't a function, it is {}.",
                describe(callee),
                type_name(&function)
            ));
        }
        self.call_value(&function, values)
    }

    #[inline(never)]
    fn host_call(&mut self, name: &str, plain: bool, args: &[V], env: &Env) -> Res<V> {
        let result = match &mut self.host {
            HostCallback::Plain(host) => {
                let public: Vec<Value> = args.iter().map(|a| self.core.export(a)).collect();
                host(name, &public).map(|value| from_public(&value, &self.core.user))
            }
            HostCallback::Live(host) => {
                let live: Vec<HostData> = args.iter().map(|a| self.core.export_live(a)).collect();
                host(name, &live).map(|data| import_live(&data, &self.core.user))
            }
        };
        match result {
            Ok(value) => Ok(value),
            // A bare name nobody declared and the host would not answer: C# says "There is no 'x' to call, nothing of
            // that name was declared" and what it nearly was, the host's own reason is kept after it
            Err(e) if plain => fail(format!(
                "There is no '{name}' to call, nothing of that name was declared and the host had no answer: {e}{}",
                crate::suggest::nearest(name, visible_names(env).iter().map(String::as_str))
            )),
            Err(e) => fail(format!("Host call '{name}' failed: {e}")),
        }
    }

    /// Calls a function value, a script's or the library's.
    pub fn call_value(&mut self, function: &V, args: Vec<V>) -> Res<V> {
        match function {
            V::Func(closure) => self.call_closure(closure, args),
            V::Builtin(builtin) => library::call_builtin(self, builtin, &args),
            V::Native(native) => self.call_native(native.index, &native.name, &args),
            V::HostFn(function) => {
                let result = match &function.call {
                    HostCall::Plain(call) => {
                        let public: Vec<Value> = args.iter().map(|a| self.core.export(a)).collect();
                        call(&public)
                    }
                    HostCall::Live(call) => {
                        let live: Vec<HostData> =
                            args.iter().map(|a| self.core.export_live(a)).collect();
                        call(&live)
                    }
                };
                match result {
                    Ok(data) => Ok(import_live(&data, &self.core.user)),
                    Err(message) => fail(format!("{}: {message}", function.name)),
                }
            }
            other => fail(format!(
                "That isn't a function, it is {}.",
                type_name(other)
            )),
        }
    }

    /// Calls a function the host defined. It is taken out of the table while it runs, so a script can't make it call
    /// itself through the table (it has no way to call back into the runtime) and the runtime isn't borrowed.
    fn call_native(&mut self, index: usize, name: &str, args: &[V]) -> Res<V> {
        self.check_cancel()?;
        let Some(mut function) = self.core.natives.get_mut(index).and_then(Option::take) else {
            return fail(format!("'{name}' is being called from inside itself."));
        };
        let result = match &mut function {
            NativeFn::Plain(call) => {
                let public: Vec<Value> = args.iter().map(|a| self.core.export(a)).collect();
                call(&public).map(|value| from_public(&value, &self.core.user))
            }
            NativeFn::Live(call) => {
                let live: Vec<HostData> = args.iter().map(|a| self.core.export_live(a)).collect();
                call(&live).map(|data| import_live(&data, &self.core.user))
            }
        };
        self.core.natives[index] = Some(function);
        match result {
            Ok(value) => Ok(value),
            Err(message) => fail(format!("{name}() failed: {message}")),
        }
    }

    fn call_closure(&mut self, closure: &Rc<Closure>, args: Vec<V>) -> Res<V> {
        if self.depth >= MAX_CALL_DEPTH {
            return fail(format!(
                "Calls went {MAX_CALL_DEPTH} deep, a function that calls itself and never stops?"
            ));
        }
        self.check_cancel()?;
        self.check_stack()?;
        let def = &closure.def;
        let scope = new_scope(Some(&closure.env));
        // A parameter that isn't handed over (or is handed null) is its default, worked out in the function's own
        // scope so it can go by the parameters before it
        for (i, param) in def.params.iter().enumerate() {
            let mut value = args.get(i).cloned().unwrap_or(V::Null);
            if matches!(value, V::Null)
                && let Some(Some(fallback)) = def.defaults.get(i)
            {
                value = self.eval(fallback, &scope)?;
            }
            declare(&scope, param, value, false)?;
        }
        // Whatever was on its way out of the caller waits, this function has flow of its own
        let outer_flow = std::mem::replace(&mut self.flow, Flow::None);
        let outer_returned = std::mem::replace(&mut self.returned, V::Null);
        self.depth += 1;
        let result = self.exec_block(&def.body, &scope);
        self.depth -= 1;
        let returned = std::mem::replace(&mut self.returned, outer_returned);
        let flow = std::mem::replace(&mut self.flow, outer_flow);
        // A function among what comes back still counts as held here
        self.core.leave(&scope);
        let value = result?;
        Ok(if flow == Flow::Return {
            returned
        } else {
            value
        })
    }

    // ------------------------------------------------------------ includes

    /// Says which file an error was in, and keeps the text of the innermost one for a diagnostic to measure.
    fn blame(&mut self, error: Error, file: &str, text: &str) -> Error {
        if self.core.diag_site.is_none() {
            self.core.diag_site = Some((Some(file.to_string()), text.to_string()));
        }
        in_file(error, file)
    }

    /// `include("other.hor")`: runs the file in a scope of its own and hands back an object of what it declared.
    #[inline(never)]
    pub fn include(&mut self, path: &str) -> Res<V> {
        let resolved = resolve_include_path(self.files.last().map(String::as_str), path);
        let Some(resolver) = self.resolver.as_mut() else {
            // Nobody to read files, the host may know what the name is
            let public = [Value::String(resolved)];
            let answer = match &mut self.host {
                HostCallback::Plain(host) => host("__include__", &public),
                HostCallback::Live(host) => {
                    let live = [HostData::Value(public[0].clone())];
                    host("__include__", &live).map(|data| data.plain())
                }
            };
            return match answer {
                Ok(value) => Ok(from_public(&value, &self.core.user)),
                Err(e) => fail(format!("include('{path}') failed: {e}")),
            };
        };
        if self.files.contains(&resolved) {
            return fail(format!("'{path}' includes itself, round and round."));
        }
        if self.files.len() >= MAX_INCLUDE_DEPTH {
            return fail(format!(
                "Includes went {MAX_INCLUDE_DEPTH} files deep, '{path}' is one too many."
            ));
        }
        let source = resolver(&resolved)
            .map_err(|e| Error::new(format!("include('{path}') failed: {e}"), 0, 0))?;
        // What an included file defines is its own, it sees what the file that included it defined
        let mut defines = self.defines.clone();
        let processed = crate::preprocess::process(&source, &mut defines)
            .map_err(|e| self.blame(e, &resolved, &source))?;
        let program = match self.core.cache.get(&processed) {
            Some(program) => program.clone(),
            None => {
                let options = crate::parser::ParseOptions {
                    track: self.core.sources.is_some(),
                    stack_budget: self.core.stack_budget,
                };
                let program = Arc::new(
                    crate::parser::parse_program(&processed, options)
                        .map_err(|e| self.blame(e, &resolved, &processed))?,
                );
                if self.core.cache.len() >= MAX_CACHED_PROGRAMS {
                    self.core.cache.clear();
                }
                self.core.cache.insert(processed.clone(), program.clone());
                program
            }
        };
        let scope = new_scope(Some(&self.core.builtins));
        let outer_defines = std::mem::replace(&mut self.defines, defines);
        let outer_flow = std::mem::replace(&mut self.flow, Flow::None);
        self.files.push(resolved.clone());
        let result = self.run_program(&program, &scope);
        self.files.pop();
        self.flow = outer_flow;
        self.defines = outer_defines;
        result.map_err(|e| self.blame(e, &resolved, &processed))?;
        let mut module = Map::new();
        for (name, slot) in scope.vars.borrow().iter() {
            module.insert(name, slot.value.clone());
        }
        self.core.leave(&scope);
        Ok(V::obj(module))
    }
}

/// Says which file an error was in, once, the innermost file.
fn in_file(mut error: Error, path: &str) -> Error {
    if !error.message.starts_with("in '") {
        error.message = format!("in '{path}': {}", error.message);
    }
    error
}

fn is_rooted(path: &str) -> bool {
    path.starts_with(['/', '\\']) || path.chars().nth(1) == Some(':')
}

/// Where `path`, written in the file `current`, is: next to that file, with `.` and `..` worked out. Without a file
/// to be next to the path is what it was written as.
pub(crate) fn resolve_include_path(current: Option<&str>, path: &str) -> String {
    let Some(current) = current else {
        return path.to_string();
    };
    if is_rooted(path) {
        return path.to_string();
    }
    let folder = current
        .rsplit_once(['/', '\\'])
        .map_or("", |(folder, _)| folder);
    let joined = if folder.is_empty() {
        path.to_string()
    } else {
        format!("{folder}/{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split(['/', '\\']) {
        match part {
            "." => {}
            ".." if parts.last().is_some_and(|p| !p.is_empty() && *p != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn component_index(name: &str, count: usize) -> Res<usize> {
    let slot = match name {
        "x" | "r" => 0,
        "y" | "g" => 1,
        "z" | "b" => 2,
        "w" | "a" => 3,
        _ => usize::MAX,
    };
    if slot >= count {
        return fail(format!("A vector of {count} has no '{name}'."));
    }
    Ok(slot)
}

/// Which item of `count` a key names. Negative numbers count from the end.
pub(crate) fn index_of(key: &V, count: usize) -> Res<usize> {
    let V::Num(number) = key else {
        return fail(format!(
            "A list is indexed with a number, not {}.",
            type_name(key)
        ));
    };
    let mut index = number.trunc() as i64;
    if index < 0 {
        index += count as i64;
    }
    if index < 0 || index >= count as i64 {
        return fail(format!(
            "There is no item {} in a list of {count}.",
            fmt_num(*number)
        ));
    }
    Ok(index as usize)
}

/// `item in container`: a key of an object, an item of a list, a piece of a text.
pub(crate) fn contains(container: &V, item: &V) -> Res<bool> {
    match container {
        V::Obj(map) => Ok(map.borrow().contains_key(&text_of(item))),
        V::List(items) => Ok(items.borrow().iter().any(|other| equal(other, item))),
        V::Str(text) => match item {
            V::Str(piece) => Ok(text.contains(&**piece)),
            other => fail(format!(
                "Only a text can be in a text, not {}.",
                type_name(other)
            )),
        },
        V::Host(host) => {
            let name = match item {
                V::Str(member) => member.to_string(),
                other => text_of(other),
            };
            let found = host
                .try_borrow_mut()
                .map_err(|_| Error::new("That host value is busy.", 0, 0))?
                .get(&name);
            Ok(!matches!(
                found,
                crate::host::HostMember::Missing | crate::host::HostMember::Value(Value::Null)
            ))
        }
        V::Null => Ok(false),
        other => fail(format!(
            "Nothing is in {}, 'in' looks in an object, a list or a text.",
            type_name(other)
        )),
    }
}

/// An operator on two values, `&&`, `||`, `??` and `in` already dealt with.
pub(crate) fn operate(op: &str, l: &V, r: &V) -> Res<V> {
    match op {
        "==" => return Ok(V::Bool(equal(l, r))),
        "!=" => return Ok(V::Bool(!equal(l, r))),
        _ => {}
    }
    // A text on either side of a + joins the two
    if op == "+" && (matches!(l, V::Str(_)) || matches!(r, V::Str(_))) {
        return Ok(V::text(format!("{}{}", text_of(l), text_of(r))));
    }
    match (l, r) {
        (V::Num(a), V::Num(b)) => operate_numbers(op, *a, *b),
        (V::Str(a), V::Str(b)) => {
            let order = a.as_bytes().cmp(b.as_bytes());
            match op {
                "<" => Ok(V::Bool(order.is_lt())),
                ">" => Ok(V::Bool(order.is_gt())),
                "<=" => Ok(V::Bool(order.is_le())),
                ">=" => Ok(V::Bool(order.is_ge())),
                _ => fail(format!("Two texts can't be put through '{op}'.")),
            }
        }
        (V::Bool(a), V::Bool(b)) => match op {
            "|" => Ok(V::Bool(*a | *b)),
            "&" => Ok(V::Bool(*a & *b)),
            _ => fail(format!("Two booleans can't be put through '{op}'.")),
        },
        (V::List(a), V::List(b)) if op == "+" => {
            let mut joined = a.borrow().0.clone();
            joined.extend(b.borrow().iter().cloned());
            Ok(V::list(joined))
        }
        _ => operate_vectors(op, l, r),
    }
}

fn operate_numbers(op: &str, a: f64, b: f64) -> Res<V> {
    Ok(match op {
        "+" => V::Num(a + b),
        "-" => V::Num(a - b),
        "*" => V::Num(a * b),
        "/" => V::Num(a / b),
        "%" => V::Num(a % b),
        "<" => V::Bool(a < b),
        ">" => V::Bool(a > b),
        "<=" => V::Bool(a <= b),
        ">=" => V::Bool(a >= b),
        "&" => V::Bool(a != 0.0 && b != 0.0),
        "|" => V::Bool(a != 0.0 || b != 0.0),
        _ => return fail(format!("Two numbers can't be put through '{op}'.")),
    })
}

fn operate_vectors(op: &str, l: &V, r: &V) -> Res<V> {
    // A number on one side scales (or shifts) every component of the vector on the other
    let (a, b) = match (l, r) {
        (V::Vec(a), V::Vec(b)) => (*a, *b),
        (V::Vec(a), V::Num(n)) => (
            *a,
            VecN {
                n: a.n,
                c: [*n as f32; 4],
            },
        ),
        (V::Num(n), V::Vec(b)) => (
            VecN {
                n: b.n,
                c: [*n as f32; 4],
            },
            *b,
        ),
        _ => {
            return fail(format!(
                "{} and {} can't be put through '{op}'.",
                type_name(l),
                type_name(r)
            ));
        }
    };
    if a.n != b.n {
        return fail(format!(
            "A vector of {} and a vector of {} don't go together.",
            a.n, b.n
        ));
    }
    let mut out = a;
    for i in 0..a.n {
        out.c[i] = match op {
            "+" => a.c[i] + b.c[i],
            "-" => a.c[i] - b.c[i],
            "*" => a.c[i] * b.c[i],
            "/" => a.c[i] / b.c[i],
            _ => return fail(format!("Two vectors can't be put through '{op}'.")),
        };
    }
    Ok(V::Vec(out))
}

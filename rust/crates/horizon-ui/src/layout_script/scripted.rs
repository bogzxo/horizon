//! A layout script that stays alive: the C# `UIScriptedLayout` and the owner it belongs to (`IUIScriptOwner`).
//!
//! [`ScriptedLayout::load`] runs a `.hor` layout into a [`Ui`] and keeps the script's runtimes, so that what the
//! script handed out can be called when something happens: a function in `on_click: func() { ... }`, or one of the
//! script's globals named `on_tick`, `on_key` and `on_resize`. A handler can be a name as well
//! (`on_click: "save"`), which the program answers with [`ScriptedLayout::on`].
//!
//! A layout can belong to a [`ScriptOwner`], a script with a runtime of its own (one of Hex's extensions). The owner
//! calls what it handed the layout (`ui.on_tick`, `ui.on_key`, `ui.on_resize`), says when it has failed, and is left
//! alone after that: an error is kept once, with the file and what was being done, and nothing of the owner's is
//! called again. [`ScriptedLayout::error`] and [`ScriptedLayout::take_error`] are how a host shows it.
//!
//! What a script calls on its layout (`ui` in C#) are the host functions `ui.get(layout, name)`, `ui.file(layout)`,
//! `ui.kind(layout)`, `ui.size(layout)`, `ui.visible(layout)`, `ui.close(layout)`, `ui.on_tick(layout, function)`,
//! `ui.on_key(layout, function)` and `ui.on_resize(layout, function)`, `layout` being the first argument every handler
//! of the layout is called with.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec2;
use horizon_hidl::{Runtime, Value};

use super::{
    HandlerBinding, HandlerRef, IncludeResolver, LayoutEvent, LayoutHost, UiLayout,
    run_script_or_undo, share,
};
use crate::controls::{NumericBox, Slider, TextBox, Toggle};
use crate::design::{DrawingPanel, DrawingPointer, DrawingPointerKind};
use crate::panels::Collapsible;
use crate::skin::{AssetResolver, Skin, SkinnedSurface};
use crate::widget::Action;
use crate::{Ui, Widget, WidgetId};

type Outcome = Result<(), String>;

/// What the host answers a script's calls with.
pub type HostCall<'h> = dyn FnMut(&str, &[Value]) -> Result<Value, String> + 'h;

/// Whoever a [`ScriptedLayout`] belongs to: a script with a runtime of its own, which its handlers, `on_tick` and the
/// rest are called on. A call that goes wrong is said with [`fail`](Self::fail) and the owner is left alone after.
pub trait ScriptOwner {
    /// What it's called, what its layouts say they're of.
    fn name(&self) -> &str;

    /// What went wrong with it, `None` while nothing has.
    fn failed(&self) -> Option<&str>;

    /// Calls a function it handed over, with the layout as the host the function calls (`compositor.*`, `ui.*`).
    fn invoke(
        &mut self,
        function: &Value,
        arguments: &[Value],
        host: &mut HostCall<'_>,
    ) -> Result<Value, String>;

    /// Says it has failed. Only the first is kept.
    fn fail(&mut self, message: String);
}

/// A shared owner, what every layout of one holds.
pub type SharedOwner = Rc<RefCell<dyn ScriptOwner>>;

/// An owner that is a [`Runtime`]: the script an extension was written as, whose functions the layouts call.
pub struct RuntimeOwner {
    name: String,
    runtime: Runtime,
    failed: Option<String>,
}

impl RuntimeOwner {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            runtime: {
                let mut runtime = Runtime::new();
                runtime.set_handle_properties(true);
                runtime
            },
            failed: None,
        }
    }

    /// The runtime the owner's script runs in.
    pub fn runtime_mut(&mut self) -> &mut Runtime {
        &mut self.runtime
    }

    /// Shares it, the way layouts hold their owner.
    pub fn shared(self) -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(self))
    }
}

impl ScriptOwner for RuntimeOwner {
    fn name(&self) -> &str {
        &self.name
    }

    fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    fn invoke(
        &mut self,
        function: &Value,
        arguments: &[Value],
        host: &mut HostCall<'_>,
    ) -> Result<Value, String> {
        self.runtime
            .call(function, arguments, host)
            .map_err(|error| error.to_string())
    }

    fn fail(&mut self, message: String) {
        if self.failed.is_none() {
            self.failed = Some(message);
        }
    }
}

/// The owner of a layout the program drives itself: it has no script to call, so it only keeps what went wrong.
struct LocalOwner {
    name: String,
    failed: Option<String>,
}

impl ScriptOwner for LocalOwner {
    fn name(&self) -> &str {
        &self.name
    }

    fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    fn invoke(
        &mut self,
        _function: &Value,
        _arguments: &[Value],
        _host: &mut HostCall<'_>,
    ) -> Result<Value, String> {
        Err(format!(
            "{} has no script to call a function of the owner's in.",
            self.name
        ))
    }

    fn fail(&mut self, message: String) {
        if self.failed.is_none() {
            self.failed = Some(message);
        }
    }
}

/// What a layout hands the host that is making a component of a kind of the host's own.
pub struct KindRequest<'a> {
    pub ui: &'a mut Ui,
    /// What the component goes into, none for the top of the UI. It is the host that adds it there.
    pub parent: Option<WidgetId>,
    /// Every property the script wrote, the ones every component has (`size`, `anchor`, `on_*`) included, which the
    /// layout applies itself after the host has made the component.
    pub props: &'a [(String, Value)],
}

type KindMake = dyn Fn(KindRequest<'_>) -> Result<WidgetId, String>;
type KindSet = dyn Fn(&mut Ui, WidgetId, &str, &Value) -> Result<bool, String>;
type KindGet = dyn Fn(&Ui, WidgetId, &str) -> Result<Option<Value>, String>;

pub(super) struct HostKind {
    accepted: Vec<String>,
    make: Box<KindMake>,
    set: Option<Box<KindSet>>,
    get: Option<Box<KindGet>>,
}

/// The kinds of component a host makes known to layouts (C# `UIModule.Register<T>` and `AddKind<T>`), so that
/// `compositor.terminal_panel({ ... })` makes what the host's function makes. The layout checks the properties
/// against the ones the kind says it takes, adds the component to the parent, and puts on it everything every
/// component has.
///
/// ```ignore
/// let kinds = HostKinds::new().register("terminal_panel", &["min_pane"], |request| {
///     Ok(match request.parent {
///         Some(parent) => request.ui.add_child(parent, TerminalPanel::new()),
///         None => request.ui.add(TerminalPanel::new()),
///     })
/// });
/// ```
#[derive(Clone, Default)]
pub struct HostKinds {
    kinds: BTreeMap<String, Rc<HostKind>>,
}

impl HostKinds {
    pub fn new() -> Self {
        Self::default()
    }

    /// A kind by its script name, taking the properties `accepted` besides the ones every component has.
    pub fn register(
        mut self,
        name: &str,
        accepted: &[&str],
        make: impl Fn(KindRequest<'_>) -> Result<WidgetId, String> + 'static,
    ) -> Self {
        self.kinds.insert(
            name.to_owned(),
            Rc::new(HostKind {
                accepted: accepted.iter().map(|key| (*key).to_owned()).collect(),
                make: Box::new(make),
                set: None,
                get: None,
            }),
        );
        self
    }

    /// What a script writes and reads of a component of the kind `name` after it is made (`terminal.min_pane = 2`).
    /// `set` says whether the property is one of the kind's, `get` gives it or `None`.
    pub fn properties(
        mut self,
        name: &str,
        set: impl Fn(&mut Ui, WidgetId, &str, &Value) -> Result<bool, String> + 'static,
        get: impl Fn(&Ui, WidgetId, &str) -> Result<Option<Value>, String> + 'static,
    ) -> Self {
        if let Some(entry) = self.kinds.get_mut(name).and_then(Rc::get_mut) {
            entry.set = Some(Box::new(set));
            entry.get = Some(Box::new(get));
        }
        self
    }

    pub fn contains(&self, name: &str) -> bool {
        self.kinds.contains_key(name)
    }

    pub(super) fn entry(&self, name: &str) -> Option<Rc<HostKind>> {
        self.kinds.get(name).cloned()
    }
}

impl HostKind {
    pub(super) fn accepted(&self) -> Vec<&str> {
        self.accepted.iter().map(String::as_str).collect()
    }

    pub(super) fn make(&self, request: KindRequest<'_>) -> Result<WidgetId, String> {
        (self.make)(request)
    }

    pub(super) fn set(
        &self,
        ui: &mut Ui,
        id: WidgetId,
        key: &str,
        value: &Value,
    ) -> Result<bool, String> {
        match &self.set {
            Some(set) => set(ui, id, key, value),
            None => Ok(false),
        }
    }

    pub(super) fn get(&self, ui: &Ui, id: WidgetId, key: &str) -> Result<Option<Value>, String> {
        match &self.get {
            Some(get) => get(ui, id, key),
            None => Ok(None),
        }
    }
}

/// What a layout is asked to be loaded with.
#[derive(Default)]
pub struct LayoutOptions<'a> {
    /// Reads the files the layout includes.
    pub resolver: Option<&'a mut IncludeResolver<'a>>,
    /// Has the controls it has art for painted with it.
    pub skin: Option<&'a Skin>,
    /// Reads the files `compositor.image({ file })` names.
    pub assets: Option<Rc<dyn AssetResolver>>,
    /// What the widgets that name no parent go into, none for the top of the UI.
    pub parent: Option<WidgetId>,
    /// Who the layout belongs to. A layout with no owner is its own.
    pub owner: Option<SharedOwner>,
    /// What it is of, `view`, `panel page` or `window`.
    pub kind: String,
    /// What `ui.close()` does besides taking the layout away.
    pub close: Option<Box<dyn FnMut(&mut Ui)>>,
    /// How much room it has, the bounds of its parent when none.
    pub room: Option<Box<dyn Fn(&Ui) -> Vec2>>,
    /// The kinds of component the host makes known besides the engine's own.
    pub kinds: Option<HostKinds>,
}

/// What a handler of a layout is: a function of the layout's script, one of the owner's, or one of the program's.
#[derive(Clone)]
enum Callable {
    /// A function of a runtime the layout kept.
    Layout { runtime: usize, function: Value },
    /// A function the owner handed the layout, called through the owner.
    Owner(Value),
}

/// What a script asked its layout for while a function of it ran.
pub(super) enum ViewRequest {
    Tick(Value),
    Key(Value),
    Resize(Value),
    Close,
}

/// What `ui` is to the script, for the length of a call.
pub(super) struct ScriptedView {
    pub handle: u64,
    pub file: Option<String>,
    pub kind: String,
    pub parts: BTreeMap<String, WidgetId>,
    pub size: Vec2,
    pub visible: bool,
    pub requests: Vec<ViewRequest>,
}

pub(super) fn next_handle() -> u64 {
    static NEXT_HANDLE: AtomicU64 = AtomicU64::new(1);
    NEXT_HANDLE.fetch_add(1, Ordering::Relaxed)
}

impl LayoutHost<'_, '_, '_> {
    /// The `ui.*` calls of a script that has its layout as `ui`.
    pub(super) fn ui_call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let Some(view) = self.scripted.as_mut() else {
            return Err(format!("{name} needs a layout that is a ScriptedLayout."));
        };
        let Some(Value::Number(handle)) = args.first() else {
            return Err(format!("{name} expects the layout as its first argument."));
        };
        if *handle as u64 != view.handle {
            return Err(format!(
                "{name} was given a layout other than the one being run."
            ));
        }
        match (name, &args[1..]) {
            ("ui.get", [part]) => {
                let part = match part {
                    Value::String(part) => part.clone(),
                    _ => return Err("ui.get expects the name of a part.".to_owned()),
                };
                let Some(id) = view.parts.get(&part).copied() else {
                    return Err(format!("the layout has nothing called '{part}'."));
                };
                let index = match self.widgets.iter().position(|w| *w == id) {
                    Some(index) => index,
                    None => {
                        self.widgets.push(id);
                        self.widgets.len() - 1
                    }
                };
                Ok(super::widget_handle(self.scope, index))
            }
            ("ui.file", []) => Ok(view.file.clone().map_or(Value::Null, Value::String)),
            ("ui.kind", []) => Ok(Value::String(view.kind.clone())),
            ("ui.size", []) => Ok(Value::Vector(vec![view.size.x, view.size.y])),
            ("ui.visible", []) => Ok(Value::Bool(view.visible)),
            ("ui.close", []) => {
                view.requests.push(ViewRequest::Close);
                Ok(Value::Null)
            }
            ("ui.on_tick", [function]) => {
                view.requests.push(ViewRequest::Tick(function.clone()));
                Ok(Value::Null)
            }
            ("ui.on_key", [function]) => {
                view.requests.push(ViewRequest::Key(function.clone()));
                Ok(Value::Null)
            }
            ("ui.on_resize", [function]) => {
                view.requests.push(ViewRequest::Resize(function.clone()));
                Ok(Value::Null)
            }
            _ => Err(format!(
                "{name} isn't something a layout can do with these arguments."
            )),
        }
    }
}

/// Whether a widget offers a choice. That its list was opened, scrolled or pointed at is no change of its value.
fn is_choice(ui: &Ui, widget: WidgetId) -> bool {
    read::<super::Dropdown<String>>(ui, widget).is_some()
        || read::<super::ListBox<String>>(ui, widget).is_some()
        || read::<super::TabPanel>(ui, widget).is_some()
}

/// Whether an action of a widget is the event that somebody waits for.
pub(super) fn is_meant(ui: &Ui, widget: WidgetId, event: &LayoutEvent, action: &Action) -> bool {
    match event {
        LayoutEvent::Changed if is_choice(ui, widget) => matches!(action, Action::Selected(_)),
        _ => event.matches(action),
    }
}

/// What a widget holds, for a handler of its `Changed`. The control may be in the skin's surface.
pub(super) fn changed_value(ui: &Ui, id: WidgetId) -> Value {
    if let Some(toggle) = read::<Toggle>(ui, id) {
        Value::Bool(toggle.on)
    } else if let Some(slider) = read::<Slider>(ui, id) {
        Value::Number(f64::from(slider.value))
    } else if let Some(text) = read::<TextBox>(ui, id) {
        Value::String(text.text().to_owned())
    } else if let Some(number) = read::<NumericBox>(ui, id) {
        Value::Number(number.value)
    } else if let Some(d) = read::<super::Dropdown<String>>(ui, id) {
        Value::String(d.selected_item().cloned().unwrap_or_default())
    } else if let Some(l) = read::<super::ListBox<String>>(ui, id) {
        Value::String(
            l.current_item()
                .and_then(|i| l.items().get(i))
                .cloned()
                .unwrap_or_default(),
        )
    } else if let Some(s) = read::<super::Selector>(ui, id) {
        Value::String(s.value().to_owned())
    } else if let Some(t) = read::<super::TabPanel>(ui, id) {
        Value::Number(t.selected() as f64)
    } else if let Some(p) = read::<super::ColorPicker>(ui, id) {
        let c = p.color();
        Value::Vector(vec![c.r, c.g, c.b, c.a])
    } else if let Some(e) = read::<crate::editor::CodeEditor>(ui, id) {
        Value::String(e.document().text())
    } else if let Some(area) = read::<crate::controls::TextArea>(ui, id) {
        Value::String(area.text().to_owned())
    } else if let Some(collapsible) = read::<Collapsible>(ui, id) {
        Value::Bool(collapsible.is_expanded())
    } else {
        Value::Null
    }
}

/// What a field of a form is set to, as a script has it (null when it isn't).
fn form_value(ui: &Ui, widget: WidgetId, key: &str) -> Value {
    let Some(form) = read::<crate::forms::FormPanel>(ui, widget) else {
        return Value::Null;
    };
    let kind = form.fields().iter().find(|f| f.key == key).map(|f| &f.kind);
    form.value(key).map_or(Value::Null, |value| {
        super::live::form_script_value(kind, value)
    })
}

/// A control as the layout made it, whether or not the skin put it in its own surface.
pub fn read<T: Widget>(ui: &Ui, id: WidgetId) -> Option<&T> {
    ui.get::<T>(id)
        .or_else(|| ui.get::<SkinnedSurface<T>>(id).map(SkinnedSurface::inner))
        .or_else(|| ui.get::<super::Styled<T>>(id).map(super::Styled::inner))
}

/// What a drawing's pointer event is to a script: `{ kind: "down" | "drag" | "up" | "move", at, shift, control }`.
fn pointer_value(pointer: &DrawingPointer) -> Value {
    let kind = match pointer.kind {
        DrawingPointerKind::Down => "down",
        DrawingPointerKind::Drag => "drag",
        DrawingPointerKind::Up => "up",
        DrawingPointerKind::Move => "move",
    };
    Value::Object(vec![
        ("kind".to_owned(), Value::String(kind.to_owned())),
        ("at".to_owned(), super::live::up(pointer.at)),
        ("shift".to_owned(), Value::Bool(pointer.shift)),
        ("control".to_owned(), Value::Bool(pointer.control)),
    ])
}

/// What the program does for a handler a layout names. The variant says what the event brings, so a handler is
/// written against the value it gets and not against an [`Action`].
pub enum Callback {
    /// A button was pressed.
    Pressed(Box<dyn FnMut(&mut Ui) -> Outcome>),
    /// A value changed; the value is what the widget holds now (null where that isn't known).
    Changed(Box<dyn FnMut(&mut Ui, &Value) -> Outcome>),
    /// A choice was made, by its index.
    Selected(Box<dyn FnMut(&mut Ui, usize) -> Outcome>),
    /// Text was entered.
    Submitted(Box<dyn FnMut(&mut Ui, &str) -> Outcome>),
    /// A command was issued.
    Command(Box<dyn FnMut(&mut Ui, u64) -> Outcome>),
    /// A named action, such as a window part.
    Custom(Box<dyn FnMut(&mut Ui, &str) -> Outcome>),
    /// Whatever the widget did, with the widget it did it.
    Any(Box<dyn FnMut(&mut Ui, WidgetId, &Action) -> Outcome>),
    /// A pointer event on a drawing (`on_pointer`), at a point of the drawing's own coordinates. A key typed over a
    /// drawing (`on_key`) is a [`Callback::Custom`] given the name of the key.
    Pointer(Box<dyn FnMut(&mut Ui, &DrawingPointer) -> Outcome>),
}

impl Callback {
    pub fn pressed(f: impl FnMut(&mut Ui) -> Outcome + 'static) -> Self {
        Self::Pressed(Box::new(f))
    }

    pub fn changed(f: impl FnMut(&mut Ui, &Value) -> Outcome + 'static) -> Self {
        Self::Changed(Box::new(f))
    }

    pub fn selected(f: impl FnMut(&mut Ui, usize) -> Outcome + 'static) -> Self {
        Self::Selected(Box::new(f))
    }

    pub fn submitted(f: impl FnMut(&mut Ui, &str) -> Outcome + 'static) -> Self {
        Self::Submitted(Box::new(f))
    }

    pub fn command(f: impl FnMut(&mut Ui, u64) -> Outcome + 'static) -> Self {
        Self::Command(Box::new(f))
    }

    pub fn custom(f: impl FnMut(&mut Ui, &str) -> Outcome + 'static) -> Self {
        Self::Custom(Box::new(f))
    }

    pub fn any(f: impl FnMut(&mut Ui, WidgetId, &Action) -> Outcome + 'static) -> Self {
        Self::Any(Box::new(f))
    }

    pub fn pointer(f: impl FnMut(&mut Ui, &DrawingPointer) -> Outcome + 'static) -> Self {
        Self::Pointer(Box::new(f))
    }

    fn kind(&self) -> &'static str {
        match self {
            Self::Pressed(_) => "press",
            Self::Changed(_) => "change",
            Self::Selected(_) => "selection",
            Self::Submitted(_) => "submit",
            Self::Command(_) => "command",
            Self::Custom(_) => "custom action",
            Self::Any(_) => "any",
            Self::Pointer(_) => "pointer",
        }
    }

    fn run(&mut self, ui: &mut Ui, widget: WidgetId, action: &Action) -> Outcome {
        match (&mut *self, action) {
            (Self::Pressed(f), Action::Pressed) => f(ui),
            (Self::Changed(f), Action::Changed) => {
                let value = changed_value(ui, widget);
                f(ui, &value)
            }
            (Self::Selected(f), Action::Selected(index)) => f(ui, *index),
            (Self::Submitted(f), Action::Submitted(text)) => f(ui, text),
            (Self::Command(f), Action::Command(command)) => f(ui, *command),
            (Self::Changed(f), Action::Custom(name)) if name.starts_with("changed:") => {
                let value = form_value(ui, widget, &name["changed:".len()..]);
                f(ui, &value)
            }
            (Self::Custom(f), Action::Custom(name)) => f(ui, name),
            (Self::Any(f), action) => f(ui, widget, action),
            (callback, action) => Err(format!(
                "a handler for a {} was given {action:?}",
                callback.kind()
            )),
        }
    }
}

/// A key press the way a script names it: a lower-case key name and the modifiers that were down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChord {
    /// `a`, `3`, `enter`, `escape`, `up`, `page_up`, `f5`, ...
    pub key: String,
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl KeyChord {
    /// The chord for a key name (`"Esc"`, `"PgUp"`, `"a"`) and the modifiers that were down.
    pub fn new(key: &str, shift: bool, alt: bool, ctrl: bool) -> Result<Self, String> {
        Ok(Self {
            key: canonical_key(key)?,
            shift,
            alt,
            ctrl,
        })
    }

    /// `"ctrl+shift+s"`, `"alt+enter"`, `"f5"`, `"ctrl++"`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let mut chord = Self {
            key: String::new(),
            shift: false,
            alt: false,
            ctrl: false,
        };
        // A trailing plus is the key, not a separator.
        let (modifiers, key) = match text.strip_suffix('+') {
            Some(rest) if !rest.is_empty() => (rest.strip_suffix('+').unwrap_or(rest), "+"),
            _ => match text.rsplit_once('+') {
                Some((modifiers, key)) => (modifiers, key),
                None => ("", text),
            },
        };
        for modifier in modifiers.split('+').filter(|m| !m.trim().is_empty()) {
            match modifier.trim().to_ascii_lowercase().as_str() {
                "shift" => chord.shift = true,
                "alt" | "option" => chord.alt = true,
                "ctrl" | "control" | "cmd" | "command" | "meta" => chord.ctrl = true,
                other => return Err(format!("'{other}' is not a modifier key.")),
            }
        }
        chord.key = canonical_key(key)?;
        Ok(chord)
    }

    /// What a script's `on_key` is told: the key, with `alt+` and `shift+` in front of it while those are held.
    pub fn script_name(&self) -> String {
        format!(
            "{}{}{}",
            if self.alt { "alt+" } else { "" },
            if self.shift { "shift+" } else { "" },
            self.key
        )
    }
}

/// The names keys have in a script, one spelling for each.
fn canonical_key(name: &str) -> Result<String, String> {
    let lower = name.trim().to_ascii_lowercase();
    let key = match lower.as_str() {
        "esc" | "escape" => "escape",
        "return" | "enter" => "enter",
        "del" | "delete" => "delete",
        "bksp" | "backspace" => "backspace",
        "spacebar" | "space" | " " => "space",
        "pgup" | "pageup" | "page_up" => "page_up",
        "pgdn" | "pgdown" | "pagedown" | "page_down" => "page_down",
        "up" | "arrowup" => "up",
        "down" | "arrowdown" => "down",
        "left" | "arrowleft" => "left",
        "right" | "arrowright" => "right",
        "tab" | "home" | "end" | "insert" => lower.as_str(),
        "plus" => "+",
        "minus" => "-",
        "comma" => ",",
        "period" | "dot" => ".",
        other => {
            let function_key = other
                .strip_prefix('f')
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n));
            let mut chars = other.chars();
            let single = chars.next().is_some_and(|c| !c.is_control()) && chars.next().is_none();
            if function_key || single {
                other
            } else {
                return Err(format!("'{name}' is not a key name."));
            }
        }
    };
    Ok(key.to_owned())
}

type TickHook = Box<dyn FnMut(&mut Ui, f32) -> Outcome>;
type KeyHook = Box<dyn FnMut(&mut Ui, &KeyChord) -> Result<bool, String>>;
type ResizeHook = Box<dyn FnMut(&mut Ui, Vec2) -> Outcome>;

/// A loaded layout and the script behind it.
pub struct ScriptedLayout {
    handle: u64,
    file: String,
    kind: String,
    layout: UiLayout,
    owner: SharedOwner,
    /// What everything the layout made is inside of, shown and hidden as one.
    root: Option<WidgetId>,
    /// The runtime of the layout, then those of the files it included.
    runtimes: Vec<Runtime>,
    /// What the script's widget handles stand for.
    widgets: Vec<WidgetId>,
    skin: Option<Skin>,
    assets: Option<Rc<dyn AssetResolver>>,
    kinds: Option<HostKinds>,
    host_kinds: Vec<(WidgetId, String)>,
    bindings: Vec<HandlerBinding>,
    callbacks: BTreeMap<String, Callback>,
    keys: Vec<(KeyChord, String)>,
    /// What the script (or its owner) said to call: `ui.on_tick`, `ui.on_key`, `ui.on_resize`.
    script_tick: Option<Callable>,
    script_key: Option<Callable>,
    script_resize: Option<Callable>,
    tick: Option<TickHook>,
    key: Option<KeyHook>,
    resize: Option<ResizeHook>,
    close: Option<Box<dyn FnMut(&mut Ui)>>,
    room: Option<Box<dyn Fn(&Ui) -> Vec2>>,
    sized: Vec2,
    visible: bool,
    closed: bool,
    error: Option<String>,
    reported: bool,
}

impl ScriptedLayout {
    /// Runs `source`, the layout in `file`, into `ui`. A script error comes back with the file in front of it.
    pub fn load(
        ui: &mut Ui,
        source: &str,
        file: impl Into<String>,
        options: LayoutOptions<'_>,
    ) -> Result<Self, String> {
        let file = file.into();
        let LayoutOptions {
            resolver,
            skin,
            assets,
            parent,
            owner,
            kind,
            close,
            room,
            kinds,
        } = options;
        let kind = if kind.is_empty() {
            "layout".to_owned()
        } else {
            kind
        };
        let owner: SharedOwner = owner.unwrap_or_else(|| {
            Rc::new(RefCell::new(LocalOwner {
                name: file.clone(),
                failed: None,
            }))
        });
        let mut host = LayoutHost::new(ui, share(resolver), BTreeSet::new(), 0);
        host.keep_functions = true;
        host.skin = skin.cloned();
        host.assets = assets.clone();
        host.kinds = kinds.clone().map(Rc::new);
        host.default_parent = parent;
        let mut runtime = Runtime::new();
        let vars = run_script_or_undo(&mut runtime, source, &mut host)
            .map_err(|e| format!("{file}: {e}"))?;
        let handle = host.scope;
        let widgets = host.widgets.clone();
        let host_kinds = std::mem::take(&mut host.host_kinds);
        let included = std::mem::take(&mut host.included);
        let closed = host.closed;
        let layout = UiLayout::finished(host, &vars, file.clone());
        let mut runtimes = vec![runtime];
        runtimes.extend(included);
        let bindings = layout.handlers.clone();
        Ok(Self {
            handle,
            file,
            kind,
            layout,
            owner,
            root: parent,
            runtimes,
            widgets,
            skin: skin.cloned(),
            assets,
            kinds,
            host_kinds,
            bindings,
            callbacks: BTreeMap::new(),
            keys: Vec::new(),
            script_tick: None,
            script_key: None,
            script_resize: None,
            tick: None,
            key: None,
            resize: None,
            close,
            room,
            sized: Vec2::ZERO,
            visible: true,
            closed,
            error: None,
            reported: false,
        })
    }

    /// The file the layout came from.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// What it is of, `view`, `panel page`, `window` or `layout`.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// The owner, which is told when something of the layout's goes wrong.
    pub fn owner(&self) -> &SharedOwner {
        &self.owner
    }

    /// What everything the layout made is inside of.
    pub fn root(&self) -> Option<WidgetId> {
        self.root
    }

    pub fn layout(&self) -> &UiLayout {
        &self.layout
    }

    /// A named part of the layout: `let input = compositor.textbox(...)` is `get("input")`.
    pub fn get(&self, name: &str) -> Option<WidgetId> {
        self.layout.get(name)
    }

    /// The handlers the layout names, with the widget and event of each.
    pub fn bindings(&self) -> &[HandlerBinding] {
        &self.bindings
    }

    /// The names of the handlers the layout asks for that the program has not registered.
    pub fn missing_handlers(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .bindings
            .iter()
            .filter_map(|binding| match &binding.handler {
                HandlerRef::Name(name) if !self.callbacks.contains_key(name) => Some(name.as_str()),
                _ => None,
            })
            .chain(
                self.keys
                    .iter()
                    .map(|(_, name)| name.as_str())
                    .filter(|name| !self.callbacks.contains_key(*name)),
            )
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    // ---- what the program answers ----------------------------------------------------------------------------

    /// Answers the handler `name` the layout asks for (`on_click: "save"`).
    pub fn on(&mut self, name: impl Into<String>, callback: Callback) -> &mut Self {
        self.callbacks.insert(name.into(), callback);
        self
    }

    /// Has a key (`"ctrl+s"`, `"escape"`) run the handler `name`.
    pub fn bind_key(
        &mut self,
        chord: &str,
        handler: impl Into<String>,
    ) -> Result<&mut Self, String> {
        self.keys.push((KeyChord::parse(chord)?, handler.into()));
        Ok(self)
    }

    /// Called every frame, after the script's own.
    pub fn on_tick(&mut self, hook: impl FnMut(&mut Ui, f32) -> Outcome + 'static) -> &mut Self {
        self.tick = Some(Box::new(hook));
        self
    }

    /// Called with every key that no bound key took and the script did not, returning whether it was used.
    pub fn on_key(
        &mut self,
        hook: impl FnMut(&mut Ui, &KeyChord) -> Result<bool, String> + 'static,
    ) -> &mut Self {
        self.key = Some(Box::new(hook));
        self
    }

    /// Called when the room the layout has changes (and the first time it's on screen), after the script's own.
    pub fn on_resize(&mut self, hook: impl FnMut(&mut Ui, Vec2) -> Outcome + 'static) -> &mut Self {
        self.resize = Some(Box::new(hook));
        self
    }

    /// What an owner hands the layout to call on every tick, `ui.on_tick = function` in C#. Null takes it away.
    pub fn set_owner_tick(&mut self, function: Value) {
        self.script_tick = Self::owned(function);
    }

    /// What an owner hands the layout to call for keys, `ui.on_key = function`: `function(layout, key)`, where `key`
    /// is the key's name with `alt+` and `shift+` in front while those are held, returning true when it took it.
    pub fn set_owner_key(&mut self, function: Value) {
        self.script_key = Self::owned(function);
    }

    /// What an owner hands the layout to call when its room changes, `ui.on_resize = function`: `function(layout, size)`.
    pub fn set_owner_resize(&mut self, function: Value) {
        self.script_resize = Self::owned(function);
        self.sized = Vec2::ZERO;
    }

    fn owned(function: Value) -> Option<Callable> {
        Self::made(function, None)
    }

    /// A function handed to the layout, which runs where it was made: in the runtime `origin` names, or the owner's.
    fn made(function: Value, origin: Option<usize>) -> Option<Callable> {
        if matches!(function, Value::Null) {
            return None;
        }
        Some(match origin {
            Some(runtime) => Callable::Layout { runtime, function },
            None => Callable::Owner(function),
        })
    }

    // ---- running it -------------------------------------------------------------------------------------------

    /// Once per frame: tells the layout the time passed (`on_resize` first when its room changed, then `on_tick`),
    /// then answers what the widgets did (taking it from [`Ui::drain_actions`]). What the layout has no handler for
    /// comes back, for whoever else listens. A failed layout takes nothing.
    pub fn update(&mut self, ui: &mut Ui, dt: f32) -> Vec<(WidgetId, Action)> {
        if self.finished() {
            return Vec::new();
        }
        self.tick(ui, dt);
        let actions: Vec<_> = ui.drain_actions().collect();
        self.dispatch(ui, actions)
    }

    /// The room the layout has, what `ui.size` says.
    pub fn room(&self, ui: &Ui) -> Vec2 {
        match &self.room {
            Some(room) => room(ui),
            None => match self.root {
                Some(root) => ui.bounds(root).map_or(Vec2::ZERO, |bounds| bounds.size()),
                // Top-level scripts attach directly to the viewport without a synthetic root.
                None => ui.viewport().size(),
            },
        }
    }

    /// The hooks of every frame without taking the widgets' actions: `on_resize` when the room changed, then
    /// `on_tick`, the script's before the program's.
    pub fn tick(&mut self, ui: &mut Ui, dt: f32) {
        if self.finished() {
            return;
        }
        let now = self.room(ui);
        if now != self.sized && now.x > 0.0 && now.y > 0.0 {
            self.sized = now;
            let layout = Value::Number(self.handle as f64);
            if let Some(callable) = self.script_resize.clone() {
                let args = vec![layout, Value::Vector(vec![now.x, now.y])];
                self.invoke(ui, &callable, args, "on_resize");
            } else if self.has_global("on_resize") {
                let args = [
                    Value::Number(f64::from(now.x)),
                    Value::Number(f64::from(now.y)),
                ];
                self.call_global(ui, "on_resize", &args);
            }
            if let Some(mut hook) = self.resize.take() {
                let outcome = hook(ui, now);
                self.resize = Some(hook);
                self.check("on_resize", outcome);
            }
        }
        if self.finished() {
            return;
        }
        if let Some(callable) = self.script_tick.clone() {
            let args = vec![
                Value::Number(self.handle as f64),
                Value::Number(f64::from(dt)),
            ];
            self.invoke(ui, &callable, args, "on_tick");
        } else if self.has_global("on_tick") {
            self.call_global(ui, "on_tick", &[Value::Number(f64::from(dt))]);
        }
        if self.finished() {
            return;
        }
        if let Some(mut hook) = self.tick.take() {
            let outcome = hook(ui, dt);
            self.tick = Some(hook);
            self.check("on_tick", outcome);
        }
        self.poll_drawings(ui);
    }

    /// Answers what was done on the drawings of the layout: a drawing keeps the pointer events and keys it has had
    /// until they are asked for, and the handlers of its `on_pointer` and `on_key` are run with each, in order. A
    /// script's function is handed what C# hands its handler: `{ kind, at, shift, control }` for a pointer, the name
    /// of the key for a key.
    fn poll_drawings(&mut self, ui: &mut Ui) {
        if self.finished() {
            return;
        }
        let mut widgets: Vec<WidgetId> = Vec::new();
        for binding in &self.bindings {
            if matches!(
                binding.event,
                LayoutEvent::DrawingPointer | LayoutEvent::DrawingKey
            ) && !widgets.contains(&binding.widget)
            {
                widgets.push(binding.widget);
            }
        }
        for widget in widgets {
            let (pointers, keys) = match ui.get_mut::<DrawingPanel>(widget) {
                Some(drawing) => (
                    drawing.drain_pointers().collect::<Vec<_>>(),
                    drawing.drain_keys().collect::<Vec<_>>(),
                ),
                None => continue,
            };
            for pointer in pointers {
                self.run_drawing(ui, widget, &LayoutEvent::DrawingPointer, Some(&pointer), "");
            }
            for key in keys {
                self.run_drawing(ui, widget, &LayoutEvent::DrawingKey, None, &key);
            }
        }
    }

    fn run_drawing(
        &mut self,
        ui: &mut Ui,
        widget: WidgetId,
        event: &LayoutEvent,
        pointer: Option<&DrawingPointer>,
        key: &str,
    ) {
        let wanted: Vec<HandlerRef> = self
            .bindings
            .iter()
            .filter(|b| b.widget == widget && b.event == *event)
            .map(|b| b.handler.clone())
            .collect();
        for handler in wanted {
            if self.finished() {
                return;
            }
            match handler {
                HandlerRef::Function { runtime, function } => {
                    let first = match pointer {
                        Some(pointer) => pointer_value(pointer),
                        None => Value::String(key.to_owned()),
                    };
                    let mut args = vec![first, self.handle_of(widget)];
                    if let Value::Function(f) = &function {
                        args.truncate(f.params.len());
                    }
                    let callable = Callable::Layout { runtime, function };
                    let doing = if pointer.is_some() {
                        "handling on_pointer"
                    } else {
                        "handling on_key"
                    };
                    self.invoke(ui, &callable, args, doing);
                }
                HandlerRef::Name(name) => {
                    let Some(mut callback) = self.callbacks.remove(&name) else {
                        let doing = format!("running handler '{name}' for a drawing");
                        self.check(
                            &doing,
                            Err(format!(
                                "the program has not registered a handler called '{name}'"
                            )),
                        );
                        return;
                    };
                    let outcome = match (&mut callback, pointer) {
                        (Callback::Pointer(f), Some(pointer)) => f(ui, pointer),
                        (Callback::Custom(f), None) => f(ui, key),
                        (Callback::Any(f), _) => f(ui, widget, &Action::Custom(key.to_owned())),
                        (other, _) => Err(format!(
                            "a {} handler can't take what a drawing's {} brings",
                            other.kind(),
                            if pointer.is_some() { "pointer" } else { "key" }
                        )),
                    };
                    self.callbacks.insert(name.clone(), callback);
                    self.check(&format!("handler '{name}'"), outcome);
                }
            }
        }
    }

    /// Answers what widgets did. The actions that name a widget of this layout and an event it has a handler for are
    /// run, the rest come back.
    pub fn dispatch(
        &mut self,
        ui: &mut Ui,
        actions: impl IntoIterator<Item = (WidgetId, Action)>,
    ) -> Vec<(WidgetId, Action)> {
        let mut unhandled = Vec::new();
        for (widget, action) in actions {
            let choice = is_choice(ui, widget);
            let wanted: Vec<_> = if self.finished() || !ui.is_alive(widget) {
                Vec::new()
            } else {
                self.bindings
                    .iter()
                    .filter(|b| b.widget == widget)
                    .filter_map(|b| {
                        if choice && b.event == LayoutEvent::Changed {
                            return matches!(action, Action::Selected(_))
                                .then(|| (b.handler.clone(), Action::Changed));
                        }
                        b.event
                            .matches(&action)
                            .then(|| (b.handler.clone(), action.clone()))
                    })
                    .collect()
            };
            if wanted.is_empty() {
                unhandled.push((widget, action));
                continue;
            }
            for (handler, action) in wanted {
                if self.finished() {
                    break;
                }
                self.run_handler(ui, widget, &action, &handler);
            }
        }
        unhandled
    }

    /// A key went down, with what is held. The script's `on_key` is handed `"shift+left"` first when shift is held,
    /// then `"left"` if it didn't take that. Returns whether the layout used it: a key bound with
    /// [`bind_key`](Self::bind_key), or one the script or [`on_key`](Self::on_key) took.
    pub fn press(&mut self, ui: &mut Ui, key: &str, shift: bool, alt: bool, ctrl: bool) -> bool {
        if self.finished() {
            return false;
        }
        let chord = match KeyChord::new(key, shift, alt, ctrl) {
            Ok(chord) => chord,
            Err(message) => {
                self.check("press", Err(message));
                return false;
            }
        };
        let bound: Vec<String> = self
            .keys
            .iter()
            .filter(|(wanted, _)| *wanted == chord)
            .map(|(_, name)| name.clone())
            .collect();
        if !bound.is_empty() {
            for name in bound {
                self.run_named(ui, &name, None, None, "key");
            }
            return true;
        }
        if self.script_key.is_some() || self.has_global("on_key") {
            let mut names = Vec::new();
            if shift || alt {
                names.push(chord.script_name());
            }
            names.push(chord.key.clone());
            for name in names {
                let taken = match self.script_key.clone() {
                    Some(callable) => {
                        let args = vec![Value::Number(self.handle as f64), Value::String(name)];
                        self.invoke(ui, &callable, args, "on_key")
                    }
                    None => {
                        let args = [Value::String(name), Value::Bool(shift), Value::Bool(alt)];
                        self.call_global(ui, "on_key", &args)
                    }
                };
                if matches!(taken, Some(Value::Bool(true))) {
                    return true;
                }
                if self.finished() {
                    return false;
                }
            }
        }
        if let Some(mut hook) = self.key.take() {
            let outcome = hook(ui, &chord);
            self.key = Some(hook);
            return match outcome {
                Ok(used) => used,
                Err(message) => {
                    self.check("on_key", Err(message));
                    false
                }
            };
        }
        false
    }

    // ---- state ------------------------------------------------------------------------------------------------

    /// Whether the layout is shown.
    pub fn visible(&self) -> bool {
        self.visible
    }

    /// Shows or hides everything of the layout.
    pub fn set_visible(&mut self, ui: &mut Ui, visible: bool) {
        self.visible = visible;
        match self.root {
            Some(root) => ui.set_visible(root, visible),
            None => {
                for root in &self.layout.roots {
                    ui.set_visible(*root, visible);
                }
            }
        }
    }

    /// Whether it was taken away, a window closed or the script closed it.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Takes the layout out of the UI. A closed layout runs nothing. What it was given to do on closing
    /// ([`LayoutOptions::close`]) is done once.
    pub fn close(&mut self, ui: &mut Ui) {
        if self.closed && self.layout.roots.is_empty() {
            return;
        }
        self.closed = true;
        for root in self.layout.roots.drain(..) {
            ui.remove(root);
        }
        if let Some(mut close) = self.close.take() {
            close(ui);
        }
    }

    /// Marks the layout closed without touching the UI, for a holder that took its widgets away itself.
    pub fn mark_closed(&mut self) {
        self.closed = true;
        self.layout.roots.clear();
    }

    /// The room the layout was last told it has.
    pub fn size(&self) -> Vec2 {
        self.sized
    }

    /// Whether the script or a handler failed. A failed layout is left alone.
    pub fn failed(&self) -> bool {
        self.error.is_some() || self.owner.borrow().failed().is_some()
    }

    /// What went wrong first, with the file and what was being done.
    pub fn error(&self) -> Option<String> {
        self.error.clone().or_else(|| {
            self.owner
                .borrow()
                .failed()
                .map(|message| format!("{}: {message}", self.owner.borrow().name()))
        })
    }

    /// The error, once: for a host that shows it to the user and then goes on.
    pub fn take_error(&mut self) -> Option<String> {
        if self.reported {
            return None;
        }
        let error = self.error();
        self.reported = error.is_some();
        error
    }

    // ---- inside -----------------------------------------------------------------------------------------------

    fn finished(&self) -> bool {
        self.closed || self.failed()
    }

    fn check(&mut self, doing: &str, outcome: Outcome) {
        if let Err(message) = outcome {
            let message = format!("{}: {doing}: {message}", self.file);
            if self.error.is_none() {
                self.error = Some(message.clone());
            }
            self.owner.borrow_mut().fail(message);
        }
    }

    fn has_global(&self, name: &str) -> bool {
        matches!(self.runtimes[0].get(name), Some(Value::Function(_)))
    }

    /// The handle a script sees a widget by.
    fn handle_of(&mut self, id: WidgetId) -> Value {
        let index = match self.widgets.iter().position(|w| *w == id) {
            Some(index) => index,
            None => {
                self.widgets.push(id);
                self.widgets.len() - 1
            }
        };
        super::widget_handle(self.handle, index)
    }

    fn run_handler(
        &mut self,
        ui: &mut Ui,
        widget: WidgetId,
        action: &Action,
        handler: &HandlerRef,
    ) {
        match handler {
            HandlerRef::Name(name) => self.run_named(ui, name, Some(widget), Some(action), "event"),
            HandlerRef::Function { runtime, function } => {
                let mut args = match action {
                    Action::Selected(index) => vec![Value::Number(*index as f64)],
                    Action::Submitted(text) => vec![Value::String(text.clone())],
                    Action::Command(command) => vec![Value::Number(*command as f64)],
                    Action::Changed => vec![changed_value(ui, widget)],
                    Action::Custom(message) if message.starts_with("dock.active:") => {
                        vec![Value::String(message["dock.active:".len()..].to_owned())]
                    }
                    Action::Custom(message) if message.starts_with("dock.visibility:") => {
                        let (visible, pane) = message["dock.visibility:".len()..]
                            .split_once(':')
                            .unwrap_or_default();
                        vec![Value::String(pane.to_owned()), Value::Bool(visible == "1")]
                    }
                    // C# `TreeView.OnHeaderPressed` is an `Action<int>`, the column.
                    Action::Custom(message) if message.starts_with("tree.header:") => {
                        let column = message["tree.header:".len()..]
                            .parse::<f64>()
                            .unwrap_or(0.0);
                        vec![Value::Number(column)]
                    }
                    // A key on the picked row: its id, what it was (`char`, `paste`, `escape`) and the character.
                    Action::Custom(message) if message.starts_with("tree.key:") => {
                        let mut parts = message["tree.key:".len()..].splitn(3, ':');
                        let id = parts.next().and_then(|id| id.parse::<f64>().ok());
                        let kind = parts.next().unwrap_or_default().to_owned();
                        let text = parts.next().unwrap_or_default().to_owned();
                        vec![
                            Value::Number(id.unwrap_or(0.0)),
                            Value::String(kind),
                            Value::String(text),
                        ]
                    }
                    Action::Custom(message) if message.starts_with("changed:") => {
                        let key = &message["changed:".len()..];
                        vec![Value::String(key.to_owned()), form_value(ui, widget, key)]
                    }
                    Action::Custom(message) if message.starts_with("cleared:") => {
                        vec![Value::String(message["cleared:".len()..].to_owned())]
                    }
                    Action::Pressed | Action::Custom(_) => Vec::new(),
                };
                args.push(self.handle_of(widget));
                if let Value::Function(f) = function {
                    args.truncate(f.params.len());
                }
                let callable = Callable::Layout {
                    runtime: *runtime,
                    function: function.clone(),
                };
                self.invoke(ui, &callable, args, &format!("handling {action:?}"));
            }
        }
    }

    /// Runs the program's handler `name`, for an action of `widget` or, for a key, with no widget.
    fn run_named(
        &mut self,
        ui: &mut Ui,
        name: &str,
        widget: Option<WidgetId>,
        action: Option<&Action>,
        what: &str,
    ) {
        let Some(mut callback) = self.callbacks.remove(name) else {
            let doing = format!("running handler '{name}' for a {what}");
            self.check(
                &doing,
                Err(format!(
                    "the program has not registered a handler called '{name}'"
                )),
            );
            return;
        };
        let outcome = match (widget, action) {
            (Some(widget), Some(action)) => callback.run(ui, widget, action),
            // A key has no widget, so only a handler that takes a press can be bound to one.
            _ => match &mut callback {
                Callback::Pressed(f) => f(ui),
                other => Err(format!(
                    "a {} handler can't be bound to a key",
                    other.kind()
                )),
            },
        };
        self.callbacks.insert(name.to_owned(), callback);
        self.check(&format!("handler '{name}'"), outcome);
    }

    fn call_global(&mut self, ui: &mut Ui, name: &str, args: &[Value]) -> Option<Value> {
        let function = self.runtimes[0].get(name)?;
        let callable = Callable::Layout {
            runtime: 0,
            function,
        };
        let mut full = vec![Value::Number(self.handle as f64)];
        full.extend_from_slice(args);
        self.invoke(ui, &callable, full, &format!("running {name}"))
    }

    /// Calls a function of the script or of its owner with the layout as its host, so it can make widgets, name
    /// handlers and ask its layout for things. The layout is the first argument a function of the owner's is given.
    fn invoke(
        &mut self,
        ui: &mut Ui,
        callable: &Callable,
        args: Vec<Value>,
        doing: &str,
    ) -> Option<Value> {
        if self.finished() {
            return None;
        }
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.scope = self.handle;
        let lengths = (
            self.widgets.len(),
            self.layout.roots.len(),
            self.layout.layers.len(),
            self.bindings.len(),
        );
        host.widgets = std::mem::take(&mut self.widgets);
        host.roots = std::mem::take(&mut self.layout.roots);
        host.layers = std::mem::take(&mut self.layout.layers);
        host.handlers = std::mem::take(&mut self.bindings);
        host.skin = self.skin.clone();
        host.assets = self.assets.clone();
        host.kinds = self.kinds.clone().map(Rc::new);
        host.host_kinds = std::mem::take(&mut self.host_kinds);
        host.default_parent = self.root;
        host.keep_functions = true;
        host.scripted = Some(ScriptedView {
            handle: self.handle,
            file: Some(self.file.clone()).filter(|file| !file.is_empty()),
            kind: self.kind.clone(),
            parts: self.layout.parts.clone(),
            size: self.sized,
            visible: self.visible,
            requests: Vec::new(),
        });
        // Where a function the script hands its layout (`ui.on_tick(layout, function)`) comes from: the runtime
        // that made it, or the owner's.
        let origin = match callable {
            Callable::Layout { runtime, .. } => Some(*runtime),
            Callable::Owner(_) => None,
        };

        let outcome = match callable {
            Callable::Layout { runtime, function } => match self.runtimes.get_mut(*runtime) {
                Some(slot) => {
                    host.runtime_index = *runtime;
                    let mut rt = std::mem::take(slot);
                    let result = rt
                        .call(function, &args, |name, call_args| {
                            host.call(name, call_args)
                        })
                        .map_err(|error| error.to_string());
                    self.runtimes[*runtime] = rt;
                    result
                }
                None => Err(format!("the script has no runtime {runtime}")),
            },
            Callable::Owner(function) => {
                let owner = Rc::clone(&self.owner);
                let result = owner
                    .borrow_mut()
                    .invoke(function, &args, &mut |name, call_args| {
                        host.call(name, call_args)
                    });
                result
            }
        };

        if outcome.is_err() {
            host.rollback();
            host.widgets.truncate(lengths.0);
            host.roots.truncate(lengths.1);
            host.layers.truncate(lengths.2);
            host.handlers.truncate(lengths.3);
            host.scripted = None;
            host.closed = false;
        } else if host.widgets.len() > lengths.0 || host.handlers.len() > lengths.3 {
            // A script that makes its rows anew leaves those of the old ones behind, and a handler keeps its function
            let ui = &*host.ui;
            host.roots.retain(|id| ui.is_alive(*id));
            host.layers.retain(|(id, _)| ui.is_alive(*id));
            host.handlers.retain(|handler| ui.is_alive(handler.widget));
            host.host_kinds.retain(|(id, _)| ui.is_alive(*id));
        }
        self.widgets = std::mem::take(&mut host.widgets);
        self.host_kinds = std::mem::take(&mut host.host_kinds);
        self.layout.roots = std::mem::take(&mut host.roots);
        self.layout.layers = std::mem::take(&mut host.layers);
        self.bindings = std::mem::take(&mut host.handlers);
        let requests = host
            .scripted
            .take()
            .map(|view| view.requests)
            .unwrap_or_default();
        let closing = host.closed;
        drop(host);

        for request in requests {
            match request {
                ViewRequest::Tick(function) => self.script_tick = Self::made(function, origin),
                ViewRequest::Key(function) => self.script_key = Self::made(function, origin),
                ViewRequest::Resize(function) => {
                    self.script_resize = Self::made(function, origin);
                    self.sized = Vec2::ZERO;
                }
                ViewRequest::Close => self.close(ui),
            }
        }
        if closing {
            self.close(ui);
        }
        match outcome {
            Ok(value) => Some(value),
            Err(error) => {
                self.check(doing, Err(error));
                None
            }
        }
    }
}

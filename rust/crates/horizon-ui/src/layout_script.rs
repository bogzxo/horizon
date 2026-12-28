use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::rc::Rc;

use glam::Vec2;
use horizon_core::{Color, Insets, Origin};
use horizon_graphics::effects::GlassParams;
use horizon_hidl::{Runtime, Value};
use horizon_layout::{Direction, Fill, Layout, Style};

use crate::choices::{Column, Dropdown, ListBox, Table};
use crate::compositor::{UiFit, UiModule};
use crate::containers::Group;
use crate::controls::{Breadcrumbs, Button, Label, NumericBox, ProgressBar, Slider, Spacer, TextBox, Toggle};
use crate::design::DrawingPanel;
use crate::dialogs::ColorPicker;
use crate::forms::FormPanel;
use crate::look::{Variant, text};
use crate::menus::MenuBar;
use crate::panels::{
    Collapsible, Divider, Orientation, Panel, ScrollPanel, StatusBar, TabPanel, TitleBar,
    window_action,
};
use crate::pickers::selector::Selector;
use crate::skin::{AssetResolver, Skin, SkinState, SkinnedSurface};
use crate::theme::SurfaceRole;
use crate::widget::Action;
use crate::{Ui, WidgetId};

mod application;
mod document;
mod fields;
mod kinds;
mod live;
mod properties;
mod property_help;
mod screens;
mod scripted;
mod view;
mod widgets;

use kinds::{reject, scaled};
use scripted::ScriptedView;
use widgets::{Ink, Styled};

pub use document::{
    Design, LayoutDocument, LayoutScope, LayoutTree, Preview, Reading, TreePart, is_layout_document,
};
pub use application::of_application;
pub use fields::dressed;
pub use property_help::{
    EVENT_PROPERTIES, KINDS, describe as describe_property, kind_properties,
    knows as knows_property,
};
pub use screens::{LayoutSource, ScriptedScreens};
pub use scripted::{
    Callback, HostKinds, KeyChord, KindRequest, LayoutOptions, RuntimeOwner, ScriptOwner,
    ScriptedLayout, SharedOwner, read,
};
pub use view::{LayoutView, Said};
pub use widgets::{Ink as LayoutInk, RegionImage, Styled as LayoutStyled};

const MAX_INCLUDE_DEPTH: usize = 32;

/// The text scale the C# skin starts from. A script's `text_scale` is a multiple of the skin's font, so
/// 0.4 is the size a control has when nothing is said, and the widgets here take it as a ratio of their own default.
const SKIN_TEXT_SCALE: f32 = 0.4;

/// The properties every component takes, the ones the layout itself (not the widget) reads.
const COMMON_KEYS: &[&str] = &[
    "parent",
    "pos",
    "size",
    "min_size",
    "max_size",
    "visible",
    "enabled",
    "layer",
    "z",
    "glass",
    "tooltip",
    "anchor",
    "pivot",
    "fill",
    "padding",
    "preserve_focus",
];

use crate::visual::{Visual, VisualValue};

fn visual_value<'a>(key: &str, value: &'a Value) -> Result<VisualValue<'a>, String> {
    Ok(match value {
        Value::Null => VisualValue::Null,
        Value::Bool(b) => VisualValue::Bool(*b),
        Value::String(t) => VisualValue::Text(t),
        Value::Number(n) if key != "intro_offset" => VisualValue::Number(*n as f32),
        _ => {
            let mut pair = to_vec2(value, key)?;
            if key == "intro_offset" {
                pair.y = -pair.y;
            }
            VisualValue::Pair(pair)
        }
    })
}

/// What a widget's `on_*` property listens for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayoutEvent {
    /// A button was pressed (`on_click`, `on_pressed`).
    Pressed,
    /// A value changed (`on_changed`, `on_toggled`, `on_value_changed`, `on_state_changed`, `on_text_changed`).
    Changed,
    /// A choice was made (`on_selected`, `on_selection_changed`, `on_index_changed`).
    Selected,
    /// Text was entered (`on_submit`, `on_submitted`, `on_enter`).
    Submitted,
    /// A command was issued (`on_command`).
    Command,
    /// A named custom action, such as a window part (`on_close`, `on_minimize`, ...).
    Custom(String),
    /// A pointer event on a drawing, in its own coordinates (`on_pointer`). Polled, not an [`Action`].
    DrawingPointer,
    /// A key typed over a drawing (`on_key`). Polled, not an [`Action`].
    DrawingKey,
    /// A field of a form was set (`on_changed` of a form), with its key and value.
    FieldChanged,
    /// A field of a form was cleared (`on_cleared`), with its key.
    FieldCleared,
}

impl LayoutEvent {
    /// The event an `on_*` property name stands for.
    pub fn from_property(key: &str) -> Option<Self> {
        Some(match key {
            "on_click" | "on_clicked" | "on_press" | "on_pressed" | "on_button" => Self::Pressed,
            "on_changed" | "on_toggled" | "on_value_changed" | "on_state_changed"
            | "on_text_changed" | "on_change" => Self::Changed,
            "on_selected" | "on_select" | "on_selection_changed" | "on_index_changed" => {
                Self::Selected
            }
            "on_submit" | "on_submitted" | "on_enter" => Self::Submitted,
            "on_activated" => Self::Submitted,
            "on_command" => Self::Command,
            "on_layout_changed" => Self::Custom("dock.layout".into()),
            "on_header_pressed" => Self::Custom("tree.header".into()),
            "on_tree_key" => Self::Custom("tree.key".into()),
            "on_active_changed" => Self::Custom("dock.active".into()),
            "on_visibility_changed" => Self::Custom("dock.visibility".into()),
            "on_cleared" => Self::FieldCleared,
            "on_pointer" => Self::DrawingPointer,
            "on_key" => Self::DrawingKey,
            "on_close" => Self::Custom(window_action::CLOSE.to_owned()),
            "on_minimize" => Self::Custom(window_action::MINIMIZE.to_owned()),
            "on_maximize" => Self::Custom(window_action::MAXIMIZE.to_owned()),
            "on_restore" => Self::Custom(window_action::RESTORE.to_owned()),
            _ => return None,
        })
    }

    /// Whether a widget action is this event.
    pub fn matches(&self, action: &Action) -> bool {
        match (self, action) {
            (Self::Pressed, Action::Pressed)
            | (Self::Changed, Action::Changed)
            | (Self::Selected, Action::Selected(_))
            | (Self::Submitted, Action::Submitted(_))
            | (Self::Command, Action::Command(_)) => true,
            (Self::FieldChanged, Action::Custom(name)) => name.starts_with("changed:"),
            (Self::FieldCleared, Action::Custom(name)) => name.starts_with("cleared:"),
            (Self::Custom(name), Action::Custom(other)) => {
                name == other
                    || ((name.starts_with("dock.") || name == "tree.header" || name == "tree.key")
                        && other.split_once(':').is_some_and(|(kind, _)| kind == name))
            }
            _ => false,
        }
    }
}

/// What an `on_*` property names: a handler of the program, by name (`on_click: "save"`), or a function of the
/// script itself (`on_click: func() { ... }`), which runs in the script's own runtime.
#[derive(Clone, Debug, PartialEq)]
pub enum HandlerRef {
    /// A handler the program registers with [`ScriptedLayout::on`].
    Name(String),
    /// A function a [`ScriptedLayout`] keeps the script alive for. `runtime` says which of its runtimes made it.
    Function { runtime: usize, function: Value },
}

/// An event of a widget and what the layout wants done about it.
#[derive(Clone, Debug, PartialEq)]
pub struct HandlerBinding {
    pub widget: WidgetId,
    pub event: LayoutEvent,
    pub handler: HandlerRef,
}

/// The resolver of includes, shared between a layout and the files it includes (and the interpreter, which
/// asks for the files of `include` statements).
type SharedResolver<'q, 'r> = Rc<RefCell<&'q mut IncludeResolver<'r>>>;

fn share<'q, 'r>(resolver: Option<&'q mut IncludeResolver<'r>>) -> Option<SharedResolver<'q, 'r>> {
    resolver.map(|resolver| Rc::new(RefCell::new(resolver)))
}

/// What an include or a template resolves a file name to.
pub type IncludeResolver<'r> = dyn FnMut(&str) -> Result<String, String> + 'r;

/// Loads a UIX/HIDL layout source into ui.
///
/// Uses horizon_hidl::run_with_host and exposes compositor.* constructors.
/// Widget values returned to scripts are scoped handle objects that can
/// be passed back as parent. Script variable bindings returned by
/// `run_with_host` are registered as widget names when they are widget refs, so
/// Ui::find("name") works for let name = compositor... layouts.
///
/// The screen a layout declares (`compositor.design`), its hidden layers and the layers of its
/// widgets are not part of a [`Ui`]; load with [`UiLayout::load`] and [`UiLayout::apply`] them to a module.
pub fn load_layout(ui: &mut Ui, source: &str) -> Result<Vec<(String, Value)>, String> {
    let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
    let vars = run_script_or_undo(&mut Runtime::new(), source, &mut host)?;
    host.bind_named_vars(&vars);
    Ok(vars)
}

/// Loads a UIX/HIDL layout source with include resolution.
///
/// `resolve_include` receives the include path from script and returns the
/// included source. Cycle/depth protection is enforced by the adapter.
pub fn load_layout_with_resolver<F>(
    ui: &mut Ui,
    source: &str,
    mut resolve_include: F,
) -> Result<Vec<(String, Value)>, String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    let resolver: &mut IncludeResolver<'_> = &mut resolve_include;
    let mut host = LayoutHost::new(ui, share(Some(resolver)), BTreeSet::new(), 0);
    let vars = run_script_or_undo(&mut Runtime::new(), source, &mut host)?;
    host.bind_named_vars(&vars);
    Ok(vars)
}

impl Ui {
    /// Loads a HIDL layout script into this UI.
    pub fn load_layout(&mut self, source: &str) -> Result<Vec<(String, Value)>, String> {
        load_layout(self, source)
    }

    /// Loads a HIDL layout script into this UI with include resolution.
    pub fn load_layout_with_resolver<F>(
        &mut self,
        source: &str,
        resolve_include: F,
    ) -> Result<Vec<(String, Value)>, String>
    where
        F: FnMut(&str) -> Result<String, String>,
    {
        load_layout_with_resolver(self, source, resolve_include)
    }
}

/// Runs a script in `runtime` with the layout as its host, and returns what it declared at its top level.
/// The interpreter asks the layout's resolver for the files of `include` statements as well, so a layout can
/// include another with either `include "file.hor"` or `compositor.include({ file: "file.hor" })`.
fn run_script(
    runtime: &mut Runtime,
    source: &str,
    host: &mut LayoutHost<'_, '_, '_>,
) -> Result<Vec<(String, Value)>, String> {
    if is_layout_document(source) {
        let shared = host.include_resolver.clone();
        let files = |path: &str| {
            let shared = shared.as_ref().ok_or("nothing reads files here")?;
            let source = (**shared.borrow_mut())(path)?;
            LayoutDocument::parse(&source).map(std::sync::Arc::new)
        };
        let tree = LayoutDocument::parse(source)?.preview(&files)?;
        // It only means something for a layout that is the whole module, not one made inside a template.
        if host.default_parent.is_none() {
            host.design = tree.design.map(|design| (design.size, design.fit));
        }
        return host.make_tree(&tree);
    }
    runtime.set_handle_properties(true);
    let shared = host.include_resolver.clone();
    let outcome = match shared {
        Some(shared) => runtime.run_with_resolver(
            source,
            |name, args| host.call(name, args),
            move |path: &str| {
                let mut resolver = shared.borrow_mut();
                (**resolver)(path)
            },
        ),
        None => runtime.run(source, |name, args| host.call(name, args)),
    };
    outcome.map_err(|error| error.to_string())?;
    Ok(runtime.globals())
}

/// What a script asked a drawing to draw.
enum Drawn {
    Clear,
    Rect(Vec2, Vec2, Color),
    Frame(Vec2, Vec2, f32, Color),
    Line(Vec2, Vec2, f32, Color),
    Text(String, Vec2, f32, Color),
    Fit(Vec2, Vec2, f32),
}

/// [`run_script`] that takes back what the script made when it fails, so no half of a layout is left in the UI.
fn run_script_or_undo(
    runtime: &mut Runtime,
    source: &str,
    host: &mut LayoutHost<'_, '_, '_>,
) -> Result<Vec<(String, Value)>, String> {
    let layers: Vec<_> = host.ui.hidden_layers().map(str::to_owned).collect();
    let outcome = run_script(runtime, source, host);
    if outcome.is_err() {
        host.rollback();
        host.ui.set_hidden_layers(layers);
    }
    outcome
}

/// In a stack `fill` counts along its line as well: the part takes what the others leave free, and gives back what they need.
fn share_line(ui: &Ui, parent: Option<WidgetId>, style: &mut Style) {
    let Some(Layout::Stack { direction, .. }) = parent.and_then(|parent| ui.style(parent)).map(|style| style.layout) else {
        return;
    };
    let fills = match direction {
        Direction::Vertical => style.fill.vertical(),
        Direction::Horizontal => style.fill.horizontal(),
    };
    let share = if fills { 1.0 } else { 0.0 };
    (style.grow, style.shrink) = (share, share);
}

fn widget_handle(scope: u64, index: usize) -> Value {
    Value::Object(vec![(
        horizon_hidl::HANDLE_KEY.into(),
        Value::String(format!("{scope}:{index}")),
    )])
}

type Restore = Box<dyn FnOnce(&mut Ui)>;
struct LayoutHost<'a, 'q, 'r> {
    saved_handlers: Option<Vec<HandlerBinding>>,
    saved: BTreeMap<WidgetId, Restore>,
    saved_layers: Option<Vec<String>>,
    /// What a property of a borrowed widget was before a script set it, newest last, to set back if the script fails.
    undo_props: Vec<(WidgetId, String, Value)>,
    scope: u64,
    ui: &'a mut Ui,
    created: Vec<WidgetId>,
    widgets: Vec<WidgetId>,
    roots: Vec<WidgetId>,
    default_parent: Option<WidgetId>,
    include_resolver: Option<SharedResolver<'q, 'r>>,
    include_stack: BTreeSet<String>,
    include_depth: usize,
    design: Option<(Vec2, UiFit)>,
    hidden_layers: Vec<String>,
    layers: Vec<(WidgetId, String)>,
    /// What the `on_*` properties of the widgets named.
    handlers: Vec<HandlerBinding>,
    /// The skin the controls are dressed in, if the layout was loaded with one.
    skin: Option<Skin>,
    /// Which runtime this host's script runs in: 0 for the layout's own, 1 and up for the included files.
    runtime_index: usize,
    /// The runtimes of the included files, kept for as long as a function of theirs is named by a handler.
    included: Vec<Runtime>,
    /// Whether the script outlives the load, so that a function it names can be called later.
    keep_functions: bool,
    /// Set by `compositor.close()`.
    closed: bool,
    /// Reads the files `compositor.image({ file })` names.
    assets: Option<Rc<dyn AssetResolver>>,
    /// What the script sees as `ui`, while a function of a [`ScriptedLayout`] runs.
    scripted: Option<ScriptedView>,
    /// The tooltips the widgets named.
    tooltips: Vec<(WidgetId, String)>,
    /// The kinds of component the host makes known, and which widgets of them the layout made.
    kinds: Option<Rc<HostKinds>>,
    host_kinds: Vec<(WidgetId, String)>,
}

struct CommonProps {
    visuals: Vec<(String, Value)>,
    parent: Option<WidgetId>,
    style: Style,
    visible: Option<bool>,
    enabled: Option<bool>,
    layer: Option<String>,
    z: Option<i32>,
    glass: Option<GlassParams>,
    tooltip: Option<String>,
    preserve_focus: Option<bool>,
    handlers: Vec<(LayoutEvent, HandlerRef)>,
}

type Props<'p> = Option<&'p [(String, Value)]>;

impl<'a, 'q, 'r> LayoutHost<'a, 'q, 'r> {
    /// Takes back every widget the script made, newest first, so a layout that fails leaves nothing behind.
    fn rollback(&mut self) {
        for id in self.created.drain(..).rev() {
            self.ui.remove(id);
        }
        if let Some(old) = self.saved_handlers.take() {
            self.handlers = old;
        }
        for (id, key, old) in std::mem::take(&mut self.undo_props).into_iter().rev() {
            if self.ui.is_alive(id) {
                // What was read a moment ago can be put back; if the widget can't take it any more it is left.
                let _ = self.set_live_property(id, &key, &old);
            }
        }
        for (_, restore) in std::mem::take(&mut self.saved) {
            restore(self.ui);
        }
        if let Some(layers) = self.saved_layers.take() {
            self.ui.set_hidden_layers(layers);
        }
    }
    fn new(
        ui: &'a mut Ui,
        include_resolver: Option<SharedResolver<'q, 'r>>,
        include_stack: BTreeSet<String>,
        include_depth: usize,
    ) -> Self {
        Self {
            ui,
            saved_handlers: None,
            saved: BTreeMap::new(),
            saved_layers: None,
            undo_props: Vec::new(),
            scope: scripted::next_handle(),
            created: Vec::new(),
            widgets: Vec::new(),
            roots: Vec::new(),
            default_parent: None,
            include_resolver,
            include_stack,
            include_depth,
            design: None,
            hidden_layers: Vec::new(),
            layers: Vec::new(),
            handlers: Vec::new(),
            skin: None,
            runtime_index: 0,
            included: Vec::new(),
            keep_functions: false,
            closed: false,
            assets: None,
            scripted: None,
            tooltips: Vec::new(),
            kinds: None,
            host_kinds: Vec::new(),
        }
    }

    /// The event a widget raises for what a script names: a toggle says `Changed` where a button says `Pressed`,
    /// and a form says which field it was.
    fn event_for(&self, id: WidgetId, event: LayoutEvent) -> LayoutEvent {
        match event {
            LayoutEvent::Pressed if read::<Toggle>(self.ui, id).is_some() => LayoutEvent::Changed,
            LayoutEvent::Changed if read::<FormPanel>(self.ui, id).is_some() => {
                LayoutEvent::FieldChanged
            }
            other => other,
        }
    }

    fn observe_event(&mut self, id: WidgetId, event: &LayoutEvent) -> Result<(), String> {
        if matches!(event,LayoutEvent::Custom(name) if name.starts_with("dock.")) {
            control_mut::<crate::dock_widget::DockHost>(self.ui, id)?.observe_changes();
        }
        Ok(())
    }

    fn property(&mut self, args: &[Value]) -> Result<Value, String> {
        let [handle, Value::String(key), rest @ ..] = args else {
            return Err("Expected a widget and property".into());
        };
        let id = self.resolve_widget(handle, key)?;
        // The old name of `scale`, still read so old layouts load (C# `spr_scale`).
        let key = if key.as_str() == "spr_scale" {
            "scale"
        } else {
            key.as_str()
        };
        if let [value] = rest {
            self.save_control(id);
            if let Some(event) = LayoutEvent::from_property(key) {
                let event = self.event_for(id, event);
                self.observe_event(id, &event)?;
                let handler = if matches!(value, Value::Null) {
                    None
                } else {
                    Some(self.handler_ref(key, value)?)
                };
                self.saved_handlers
                    .get_or_insert_with(|| self.handlers.clone());
                self.handlers.retain(|h| h.widget != id || h.event != event);
                if let Some(handler) = handler {
                    self.handlers.push(HandlerBinding {
                        widget: id,
                        event,
                        handler,
                    });
                }
            } else if Visual::handles(key) {
                self.ui
                    .set_visual_property(id, key, visual_value(key, value)?)?;
            } else {
                match key {
                    "visible" => self.ui.set_visible(id, to_bool(value, key)?),
                    "enabled" => self.ui.set_enabled(id, to_bool(value, key)?),
                    "preserve_focus" => {
                        let preserve = to_bool(value, key)?;
                        self.ui.set_preserve_focus(id, preserve);
                        if let Ok(panel) = control_mut::<Panel>(self.ui, id) {
                            panel.preserve_focus = preserve;
                        }
                    }
                    "tooltip" => self.ui.set_tooltip(id, Some(&to_text(value, key)?)),
                    "text" | "label" => return self.set_text(&[handle.clone(), value.clone()]),
                    "progress" => {
                        control_mut::<ProgressBar>(self.ui, id)?.value =
                            to_f32(value, key)?.clamp(0.0, 1.0)
                    }
                    "show_text" => {
                        control_mut::<ProgressBar>(self.ui, id)?.show_text = to_bool(value, key)?
                    }
                    "state" => control_mut::<Toggle>(self.ui, id)?.on = to_bool(value, key)?,
                    "value" if read::<Slider>(self.ui, id).is_some() => {
                        let slider = control_mut::<Slider>(self.ui, id)?;
                        slider.value =
                            snap_to_step(to_f32(value, key)?, slider.min, slider.max, slider.step);
                    }
                    _ => {
                        let old = self.get_live_property(id, key)?;
                        if self.set_live_property(id, key, value)? {
                            if let (Some(old), false) = (old, self.created.contains(&id)) {
                                self.undo_props.push((id, key.to_owned(), old));
                            }
                        } else if let Some(kind) = self.host_kind_of(id) {
                            if !kind.set(self.ui, id, key, value)? {
                                return Err(format!(
                                    "Cannot set widget property '{key}' on a component of the host's"
                                ));
                            }
                        } else {
                            self.set_control_property(id, key, value)?
                        }
                    }
                }
            }
            return Ok(Value::Null);
        }
        if let Some(event) = LayoutEvent::from_property(key) {
            let event = self.event_for(id, event);
            return Ok(self
                .handlers
                .iter()
                .find(|h| h.widget == id && h.event == event)
                .map_or(Value::Null, |h| match &h.handler {
                    HandlerRef::Name(name) => Value::String(name.clone()),
                    HandlerRef::Function { function, .. } => function.clone(),
                }));
        }
        Ok(match key {
            "visible" => Value::Bool(self.ui.is_visible(id)),
            "enabled" => Value::Bool(self.ui.is_enabled(id)),
            "preserve_focus" => Value::Bool(
                read::<Panel>(self.ui, id)
                    .map_or_else(|| self.ui.preserves_focus(id), |panel| panel.preserve_focus),
            ),
            "shown" => Value::Bool(self.ui.is_shown(id)),
            "progress" => Value::Number(
                read::<ProgressBar>(self.ui, id)
                    .ok_or("Expected a progress bar")?
                    .value as f64,
            ),
            "show_text" => Value::Bool(
                read::<ProgressBar>(self.ui, id)
                    .ok_or("Expected a progress bar")?
                    .show_text,
            ),
            "state" => scripted::changed_value(self.ui, id),
            _ => match self.get_live_property(id, key)? {
                Some(value) => value,
                None => match self.host_kind_of(id) {
                    Some(kind) => kind
                        .get(self.ui, id, key)?
                        .ok_or_else(|| format!("Cannot read widget property '{key}'"))?,
                    None => self.get_control_property(id, key)?,
                },
            },
        })
    }

    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        // What takes its arguments one by one and not as an object of properties.
        match name {
            "__get_property__" | "__set_property__" => return self.property(args),
            "compositor.hidden_layers" => return self.hidden_layers(args),
            "compositor.set_text" => return self.set_text(args),
            "compositor.set_parts" => return self.set_parts(args),
            "compositor.form_get" => return self.form_get(args),
            "compositor.set_visible" => return self.set_flag(args, "set_visible"),
            "compositor.set_enabled" => return self.set_flag(args, "set_enabled"),
            "compositor.set_layer_visible" => return self.set_layer_flag(args),
            "compositor.find" => return self.find_widget(args),
            "compositor.add_page" => return self.add_page(args),
            "compositor.close" => {
                self.closed = true;
                return Ok(Value::Null);
            }
            _ if name.starts_with("ui.") => return self.ui_call(name, args),
            _ if name.starts_with("compositor.draw_") => return self.draw_call(name, args),
            _ => {}
        }
        let props = parse_props(name, args)?;
        match name {
            "compositor.label" => self.make_label(props),
            "compositor.button" => self.make_button(props),
            "compositor.toggle" => self.make_toggle(props),
            "compositor.progress_bar" => self.make_progress_bar(props),
            "compositor.slider" => self.make_slider(props),
            "compositor.textbox" => self.make_textbox(props),
            "compositor.panel" => self.make_panel(props),
            "compositor.group" => self.make_group(props),
            "compositor.stack" => self.make_stack(props),
            "compositor.grid" => self.make_grid(props),
            "compositor.scroll" => self.make_scroll(props),
            "compositor.divider" => self.make_divider(props),
            "compositor.spacer" => self.make_spacer(props),
            "compositor.list" => self.make_list(props),
            "compositor.dropdown" => self.make_dropdown(props),
            "compositor.selector" => self.make_selector(props),
            "compositor.number_box" => self.make_number_box(props),
            "compositor.tabs" => self.make_tabs(props),
            "compositor.collapsible" => self.make_collapsible(props),
            "compositor.readout" => self.make_readout(props),
            "compositor.meter" => self.make_meter(props),
            "compositor.graph" => self.make_graph(props),
            "compositor.segments" => self.make_segments(props),
            "compositor.badge" => self.make_badge(props),
            "compositor.symbol" => self.make_symbol(props),
            "compositor.notifications" => self.make_notifications(props),
            "compositor.sparks" => self.make_sparks(props),
            "compositor.tab_strip" => self.make_tab_strip(props),
            "compositor.image" => self.make_image(props),
            "compositor.window" => self.make_window(props),
            "compositor.tree_view" => self.make_tree_view(props),
            "compositor.code_editor" => self.make_code_editor(props),
            "compositor.text_area" => self.make_text_area(props),
            "compositor.breadcrumbs" => self.make_breadcrumbs(props),
            "compositor.drawing" => self.make_drawing(props),
            "compositor.dock_workspace" => self.make_dock_workspace(props),
            "compositor.code" => self.make_code(props),
            "compositor.color_picker" => self.make_color_picker(props),
            "compositor.menu_bar" => self.make_menu_bar(props),
            "compositor.status_bar" => self.make_status_bar(props),
            "compositor.title_bar" => self.make_title_bar(props),
            "compositor.table" => self.make_table(props),
            "compositor.form" => self.make_form(props),
            "compositor.include" => self.include(props),
            "compositor.design" => self.design(props),
            _ if name.strip_prefix("compositor.").is_some_and(|kind| {
                self.kinds
                    .as_ref()
                    .is_some_and(|kinds| kinds.contains(kind))
            }) =>
            {
                self.make_host_kind(&name["compositor.".len()..], props)
            }
            _ => Err(format!("unknown compositor function '{name}'")),
        }
    }

    // ---- screen and layers ----------------------------------------------------------------------------------

    /// `compositor.design({ size: vec(1600, 900), fit: "contain" })` says what screen the layout was made for.
    /// It only means something for a layout that is the whole module, not one made inside a template.
    fn design(&mut self, props: Props<'_>) -> Result<Value, String> {
        let Some(obj) = props else {
            return Err("compositor.design expects one object: { size: vec(1600, 900), fit: \"contain\" or \"stretch\" }.".to_owned());
        };
        check_props("compositor.design", Some(obj), &["size", "fit"], false)?;
        let size = match prop_value(props, "size") {
            Some(value) => to_vec2(value, "size")?,
            None => {
                return Err(
                    "compositor.design needs the size of the screen the layout was made for."
                        .to_owned(),
                );
            }
        };
        if size.x <= 0.0 || size.y <= 0.0 {
            return Err(
                "compositor.design needs a size bigger than nothing either way.".to_owned(),
            );
        }
        let fit = match prop_value(props, "fit") {
            Some(value) => parse_fit(value)?,
            None => UiFit::Contain,
        };
        if self.default_parent.is_none() {
            self.design = Some((size, fit));
        }
        Ok(Value::Null)
    }

    /// `compositor.hidden_layers(["code", "table"])` has the layers named start out hidden.
    fn hidden_layers(&mut self, args: &[Value]) -> Result<Value, String> {
        self.saved_layers
            .get_or_insert_with(|| self.ui.hidden_layers().map(str::to_owned).collect());
        let [Value::Array(layers)] = args else {
            return Err("compositor.hidden_layers expects one list of the layers that start out hidden: [\"code\", \"table\"].".to_owned());
        };
        let mut named = Vec::with_capacity(layers.len());
        for layer in layers {
            named.push(to_text(layer, "hidden_layers")?.trim().to_owned());
        }
        if self.default_parent.is_none() {
            for layer in named {
                if !layer.is_empty() && !self.hidden_layers.contains(&layer) {
                    self.ui.set_layer_visible(&layer, false);
                    self.hidden_layers.push(layer);
                }
            }
        }
        Ok(Value::Null)
    }

    // ---- what a handler can do ------------------------------------------------------------------------------

    /// `compositor.set_text(widget, "text")` sets what a label, a button or a text box says.
    fn set_text(&mut self, args: &[Value]) -> Result<Value, String> {
        let [widget, text] = args else {
            return Err(
                "compositor.set_text expects a widget and the text it should say.".to_owned(),
            );
        };
        let id = self.resolve_widget(widget, "widget")?;
        self.save_control(id);
        let text = to_text(text, "text")?;
        if let Ok(label) = control_mut::<Label>(self.ui, id) {
            label.set_text(text);
        } else if let Ok(toggle) = control_mut::<Toggle>(self.ui, id) {
            toggle.label = text;
        } else if let Ok(readout) = control_mut::<crate::display::Readout>(self.ui, id) {
            readout.value = text;
        } else if let Ok(badge) = control_mut::<crate::display::Badge>(self.ui, id) {
            badge.text = text;
        } else if let Ok(view) = control_mut::<crate::code_preview::CodePreview>(self.ui, id) {
            view.set_text(text);
        } else if let Ok(editor) = control_mut::<crate::editor::CodeEditor>(self.ui, id) {
            editor.set_text(text);
        } else if let Ok(area) = control_mut::<crate::controls::TextArea>(self.ui, id) {
            area.begin(&text);
        } else if let Some(button) = control_mut::<Button>(self.ui, id).ok() {
            button.label = text;
        } else if let Some(textbox) = control_mut::<TextBox>(self.ui, id).ok() {
            textbox.set_text(text);
        } else {
            return Err("compositor.set_text works on a label, a button or a textbox.".to_owned());
        }
        Ok(Value::Null)
    }

    /// `compositor.form_get(form, "key")` is what a field of a form is set to, null when it isn't.
    fn form_get(&mut self, args: &[Value]) -> Result<Value, String> {
        let [form, key] = args else {
            return Err("compositor.form_get expects a form and the key of a field.".to_owned());
        };
        let id = self.resolve_widget(form, "form")?;
        let key = to_text(key, "key")?;
        let form = read::<FormPanel>(self.ui, id)
            .ok_or_else(|| "compositor.form_get works on a form.".to_owned())?;
        let kind = form.fields().iter().find(|f| f.key == key).map(|f| &f.kind);
        Ok(form
            .value(&key)
            .map_or(Value::Null, |v| live::form_script_value(kind, v)))
    }

    /// `compositor.set_parts(breadcrumbs, ["Home", "Docs"])` sets the path a breadcrumbs row shows.
    fn set_parts(&mut self, args: &[Value]) -> Result<Value, String> {
        let [widget, parts] = args else {
            return Err(
                "compositor.set_parts expects a breadcrumbs row and the list of parts of its path."
                    .to_owned(),
            );
        };
        let id = self.resolve_widget(widget, "widget")?;
        self.save_control(id);
        let Value::Array(parts) = parts else {
            return Err("compositor.set_parts needs the parts as a list of texts.".to_owned());
        };
        let parts = parts
            .iter()
            .map(|part| to_text(part, "part"))
            .collect::<Result<Vec<_>, _>>()?;
        match self.ui.get_mut::<Breadcrumbs>(id) {
            Some(crumbs) => crumbs.set(parts),
            None => return Err("compositor.set_parts works on a breadcrumbs row.".to_owned()),
        }
        Ok(Value::Null)
    }

    /// What the script draws on a drawing: `compositor.draw_rect(drawing, min, max, color)`, `draw_frame(drawing,
    /// min, max, thickness, color)`, `draw_line(drawing, from, to, thickness, color)`, `draw_text(drawing, text, at,
    /// size, color)`, `draw_fit(drawing, min, max, margin)` and `draw_clear(drawing)`, in the drawing's own
    /// coordinates.
    fn draw_call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        let what = name.trim_start_matches("compositor.");
        let Some((widget, rest)) = args.split_first() else {
            return Err(format!("compositor.{what} expects the drawing first."));
        };
        let id = self.resolve_widget(widget, "drawing")?;
        let shape = |count: usize, wants: &str| -> Result<(), String> {
            if rest.len() == count {
                Ok(())
            } else {
                Err(format!("compositor.{what} expects a drawing and {wants}."))
            }
        };
        let command = match what {
            "draw_clear" => {
                shape(0, "nothing else")?;
                Drawn::Clear
            }
            "draw_rect" => {
                shape(3, "its min, its max and a color")?;
                Drawn::Rect(
                    live::down(to_vec2(&rest[0], "min")?),
                    live::down(to_vec2(&rest[1], "max")?),
                    to_color(&rest[2], "color")?,
                )
            }
            "draw_frame" => {
                shape(4, "its min, its max, a thickness and a color")?;
                Drawn::Frame(
                    live::down(to_vec2(&rest[0], "min")?),
                    live::down(to_vec2(&rest[1], "max")?),
                    to_f32(&rest[2], "thickness")?,
                    to_color(&rest[3], "color")?,
                )
            }
            "draw_line" => {
                shape(
                    4,
                    "where it starts, where it ends, a thickness and a color",
                )?;
                Drawn::Line(
                    live::down(to_vec2(&rest[0], "from")?),
                    live::down(to_vec2(&rest[1], "to")?),
                    to_f32(&rest[2], "thickness")?,
                    to_color(&rest[3], "color")?,
                )
            }
            "draw_text" => {
                shape(4, "the text, where it goes, its size and a color")?;
                Drawn::Text(
                    to_text(&rest[0], "text")?,
                    live::down(to_vec2(&rest[1], "at")?),
                    to_f32(&rest[2], "size")?,
                    to_color(&rest[3], "color")?,
                )
            }
            "draw_fit" => {
                shape(3, "the min and max of what to show and a margin")?;
                Drawn::Fit(
                    live::down(to_vec2(&rest[0], "min")?),
                    live::down(to_vec2(&rest[1], "max")?),
                    to_f32(&rest[2], "margin")?,
                )
            }
            _ => return Err(format!("unknown compositor function 'compositor.{what}'")),
        };
        self.save_control(id);
        let Ok(drawing) = control_mut::<DrawingPanel>(self.ui, id) else {
            return Err(format!("compositor.{what} works on a drawing."));
        };
        match command {
            Drawn::Clear => drawing.clear(),
            Drawn::Rect(min, max, color) => drawing.rect(min, max, color),
            Drawn::Frame(min, max, thickness, color) => drawing.frame(min, max, thickness, color),
            Drawn::Line(from, to, thickness, color) => drawing.line(from, to, thickness, color),
            Drawn::Text(text, at, size, color) => drawing.text(text, at, size, color),
            Drawn::Fit(min, max, margin) => drawing.fit(min.min(max), min.max(max), margin),
        }
        Ok(Value::Null)
    }

    /// `compositor.set_visible(widget, flag)` and `compositor.set_enabled(widget, flag)`.
    fn set_flag(&mut self, args: &[Value], which: &str) -> Result<Value, String> {
        let [widget, flag] = args else {
            return Err(format!(
                "compositor.{which} expects a widget and true or false."
            ));
        };
        let id = self.resolve_widget(widget, "widget")?;
        self.save_control(id);
        let flag = to_bool(flag, "flag")?;
        match which {
            "set_visible" => self.ui.set_visible(id, flag),
            _ => self.ui.set_enabled(id, flag),
        }
        Ok(Value::Null)
    }

    /// `compositor.set_layer_visible("code", false)` hides or shows everything on a layer.
    fn set_layer_flag(&mut self, args: &[Value]) -> Result<Value, String> {
        self.saved_layers
            .get_or_insert_with(|| self.ui.hidden_layers().map(str::to_owned).collect());
        let [layer, flag] = args else {
            return Err(
                "compositor.set_layer_visible expects a layer name and true or false.".to_owned(),
            );
        };
        let layer = to_text(layer, "layer")?;
        self.ui.set_layer_visible(&layer, to_bool(flag, "flag")?);
        Ok(Value::Null)
    }

    /// `compositor.find("name")` is the widget a layout or the program named, or null.
    fn find_widget(&mut self, args: &[Value]) -> Result<Value, String> {
        let [name] = args else {
            return Err("compositor.find expects the name of a widget.".to_owned());
        };
        let Some(id) = self.ui.find(&to_text(name, "name")?) else {
            return Ok(Value::Null);
        };
        let index = match self.widgets.iter().position(|w| *w == id) {
            Some(index) => index,
            None => {
                self.widgets.push(id);
                self.widgets.len() - 1
            }
        };
        Ok(widget_handle(self.scope, index))
    }

    // ---- controls -------------------------------------------------------------------------------------------

    /// The sizes and spacings of the skin the layout is in, those of the skin it was given or else of the one the
    /// UI is dressed in, nothing said when there is none.
    fn metrics(&self) -> crate::theme::ThemeMetrics {
        match &self.skin {
            Some(skin) => skin.theme().metrics,
            None => self
                .ui
                .skin()
                .map(|pack| pack.apply_to_theme(&crate::theme::Theme::default()).metrics)
                .unwrap_or_default(),
        }
    }

    /// The gap between the components of a stack or a grid that does not say one, the skin's `spacing`.
    /// A list of the widgets a script names, by handle, for a property that takes components (`wrap_around`).
    fn widget_list(&self, value: &Value, key: &str) -> Result<Vec<WidgetId>, String> {
        let Value::Array(items) = value else {
            return Err(format!("{key} takes a list of components."));
        };
        items
            .iter()
            .map(|item| self.resolve_widget(item, key))
            .collect()
    }

    /// The text scale a script asked for, for the components whose size comes from the theme until one is said:
    /// nothing said, or nothing above zero, is no scale of its own and leaves the theme's size for the text.
    fn explicit_scale(&self, props: Props<'_>, base: f32) -> Result<f32, String> {
        Ok(match prop_f32(props, "text_scale")? {
            Some(scale) if scale > 0.0 => self.text_px(base, scale) / base,
            _ => 0.0,
        })
    }

    /// Reads the icon file a title bar names through the layout's assets.
    pub(super) fn load_title_icon(&self, bar: &mut TitleBar) -> Result<(), String> {
        if bar.icon_file.is_empty() {
            return bar.load_icon_file(&NothingToRead);
        }
        let assets = self.assets.as_ref().ok_or_else(|| {
            format!(
                "title bar icon_file '{}' needs the layout to have assets to read it from, give the layout options an asset resolver",
                bar.icon_file
            )
        })?;
        bar.load_icon_file(&**assets)
    }

    fn skin_spacing(&self) -> f32 {
        self.metrics().spacing.unwrap_or(0.0).max(0.0)
    }

    /// The em size in pixels of text a script gave a `text_scale`, matching C# `UIFont`.
    /// C# defines `font.size` (e.g. 96 for Inter in `flat/skin.hor`, 55 for Cascadia Mono) via
    /// `stbtt_ScaleForPixelHeight`, which is `ascent - descent` rather than `units_per_em`.
    /// `horizon_graphics::Font` (fontdue/rustybuzz) interprets `px` as pixels per em, so we divide
    /// `size * factor` by `ascent(1.0) + descent(1.0)` to preserve C# baseline, line height, and glyph width.
    /// The skin is the one the layout was given, or else the one the UI is dressed in already; with
    /// neither (or a bitmap font with no `size`) the scale is a multiple of the 0.4 pixel-skin default,
    /// so a layout written for a flat skin (`text_scale: 0.13` over a font sized at 96) needs the skin on
    /// the UI before it is loaded.
    fn text_px(&self, base: f32, scale: f32) -> f32 {
        if let Some(pack) = self
            .skin
            .as_ref()
            .map(Skin::pack)
            .or_else(|| self.ui.skin())
        {
            let factor = if scale > 0.0 { scale } else { pack.text_scale };
            if factor > 0.0 {
                if let Some(size) = pack
                    .fonts
                    .iter()
                    .find(|f| f.role == "default")
                    .and_then(|f| f.size)
                    .filter(|n| *n > 0)
                {
                    return crate::theme::authored_height_to_em(
                        f32::from(size) * factor,
                        &self.ui.font,
                    );
                }
                return scaled(base, factor);
            }
        }
        if scale > 0.0 {
            scaled(base, scale)
        } else {
            base
        }
    }

    /// Effective base pixel divisor for controls that multiply their own `text_scale` / `label_scale`
    /// by the theme's body text ratio (`Button`, `Toggle`, `TextBox`, `Table`, `FormPanel`, `TabStripView`).
    /// Dividing by the active theme's body ratio prevents double-applying the skin's body scale when the
    /// UI already wears a skin, both before and after `Theme::text_size` converts ascent-descent pixels to em.
    fn theme_denom(&self, base: f32, theme_base: f32) -> f32 {
        let ratio = self
            .ui
            .theme
            .text_ratio(theme_base, crate::theme::TextRole::Body);
        if ratio.is_finite() && ratio > 0.0 {
            base * ratio
        } else {
            base
        }
    }

    fn relative_text_scale(&self, base: f32, theme_base: f32, scale: f32) -> f32 {
        self.text_px(base, scale) / self.theme_denom(base, theme_base)
    }

    fn relative_to_script(&self, base: f32, theme_base: f32, ratio: f32) -> f32 {
        ratio * self.theme_denom(base, theme_base) / self.text_px(base, 1.0)
    }

    fn make_label(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.label",
            props,
            &[
                "code_language",
                "wrap_around",
                "text",
                "text_scale",
                "bold",
                "markdown",
                "selectable",
                "wrap",
                "color",
                "dim",
                "ink_role",
                "align",
            ],
            true,
        )?;
        let mut label = Label::new(prop_text(props, "text")?.unwrap_or_default());
        if let Some(value) = prop_value(props, "color") {
            label.color = Some(to_color(value, "color")?);
        }
        label.size = self.text_px(
            label.size,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        );
        if let Some(v) = prop_value(props, "wrap") {
            label.wrap = to_bool(v, "wrap")?;
        }
        if let Some(v) = prop_value(props, "markdown") {
            label.set_markdown(to_bool(v, "markdown")?);
        }
        if let Some(v) = prop_value(props, "selectable") {
            label.selectable = to_bool(v, "selectable")?;
        }
        if let Some(language) = prop_text(props, "code_language")? {
            label.set_code_language(&language);
        }
        if let Some(v) = prop_value(props, "wrap_around") {
            label.set_wrap_around(self.widget_list(v, "wrap_around")?);
        }
        let mut ink = None;
        if let Some(role) = prop_text(props, "ink_role")? {
            ink = Some(Ink::parse(&role)?);
        }
        if let Some(value) = prop_value(props, "dim") {
            if to_bool(value, "dim")? && ink.is_none() {
                ink = Some(Ink::Muted);
            }
        }
        let bold = match prop_value(props, "bold") {
            Some(value) => to_bool(value, "bold")?,
            None => false,
        };
        let align = match prop_value(props, "align") {
            Some(value) => Some(parse_origin(value, "align")?),
            None => None,
        };
        label.align = align.unwrap_or(Origin::TopLeft);
        if ink.is_none() && !bold {
            return self.finish(label, props);
        }
        let mut styled = Styled::new(label);
        styled.ink = ink;
        styled.bold = bold;
        self.finish(styled, props)
    }

    fn make_button(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.button",
            props,
            &[
                "danger",
                "tone",
                "tinted",
                "indicator",
                "animated",
                "spr_scale",
                "label",
                "icon",
                "style",
                "flat",
                "suppress_selected_fill",
                "selected",
                "primary",
                "align",
                "lbl_scale",
            ],
            true,
        )?;
        let mut button = Button::new(prop_text(props, "label")?.unwrap_or_default());
        if let Some(icon) = prop_text(props, "icon")? {
            button.set_icon(&icon)?;
        }
        if let Some(value) = prop_value(props, "primary") {
            button.set_as(Variant::Primary, to_bool(value, "primary")?);
        }
        button.set_label_scale(self.relative_text_scale(
            14.0,
            14.0,
            prop_f32(props, "lbl_scale")?.unwrap_or_default(),
        ));
        if let Some(align) = prop_text(props, "align")? {
            button.set_align(&align)?;
        }
        if let Some(value) = prop_value(props, "danger") {
            button.set_as(Variant::Danger, to_bool(value, "danger")?);
        }
        if let Some(tone) = prop_text(props, "tone")? {
            button.set_tone_name(&tone)?;
        }
        if let Some(value) = prop_value(props, "tinted") {
            button.set_tinted(to_bool(value, "tinted")?);
        }
        if let Some(edges) = prop_text(props, "indicator")? {
            button.set_indicator_name(&edges)?;
        }
        if let Some(value) = prop_value(props, "animated") {
            button.set_animated(to_bool(value, "animated")?);
        }
        // The chosen one of a row: drawn by the button itself, and with the skin's selected art where it has some.
        let selected = match prop_value(props, "selected") {
            Some(value) => to_bool(value, "selected")?,
            None => false,
        };
        let region = self.region_of("button", props)?;
        button.set_style(&region);
        if let Some(value) = prop_value(props, "flat") {
            button.set_as(Variant::Ghost, to_bool(value, "flat")?);
        }
        if let Some(value) = prop_value(props, "suppress_selected_fill") {
            button.set_suppress_selected_fill(to_bool(value, "suppress_selected_fill")?);
        }
        button.set_selected(selected);
        self.finish_in("button", button, props)
    }

    fn make_toggle(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.toggle",
            props,
            &["label", "state", "style", "lbl_scale", "spr_scale"],
            true,
        )?;
        let mut toggle = Toggle::new(prop_text(props, "label")?.unwrap_or_default());
        toggle.set_label_scale(self.relative_text_scale(
            14.0,
            14.0,
            prop_f32(props, "lbl_scale")?.unwrap_or_default(),
        ));
        if let Some(value) = prop_value(props, "state") {
            toggle.on = to_bool(value, "state")?;
        }
        self.finish_in("toggle", toggle, props)
    }

    fn make_progress_bar(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.progress_bar",
            props,
            &[
                "progress",
                "style",
                "show_text",
                "text_scale",
                "reverse",
                "segments",
                "segment_gap",
                "ghost",
                "ghost_color",
                "fill_color",
                "track_color",
            ],
            true,
        )?;
        let mut bar = ProgressBar::new(prop_f32(props, "progress")?.unwrap_or(0.0).clamp(0.0, 1.0));
        if let Some(v) = prop_value(props, "show_text") {
            bar.show_text = to_bool(v, "show_text")?;
        }
        bar.text_size = self.text_px(
            bar.text_size,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        );
        for (key, value) in props.unwrap_or_default() {
            properties::set_bar(&mut bar, key, value)?;
        }
        bar.min = 0.0;
        bar.max = 1.0;
        self.finish_in("progress", bar, props)
    }

    fn make_slider(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.slider",
            props,
            &["min", "max", "step", "value", "style", "handle"],
            true,
        )?;
        let min = prop_f32(props, "min")?.unwrap_or(0.0);
        let max = prop_f32(props, "max")?.unwrap_or(1.0);
        let mut slider = Slider::new(min, max, prop_f32(props, "value")?.unwrap_or(min));
        if let Some(step) = prop_f32(props, "step")? {
            slider.step = step.max(0.0);
            slider.value = snap_to_step(slider.value, slider.min, slider.max, slider.step);
        }
        if let Some(handle) = prop_text(props, "handle")? {
            slider.set_handle(handle);
        }
        self.finish_in("slider", slider, props)
    }

    fn make_textbox(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.textbox",
            props,
            &[
                "text",
                "placeholder",
                "style",
                "text_scale",
                "max_length",
                "secret",
                "button",
                "button_side",
                "button_width",
            ],
            true,
        )?;
        let mut textbox = TextBox::new(prop_text(props, "text")?.unwrap_or_default());
        textbox.set_text_scale(self.relative_text_scale(
            14.0,
            14.0,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        ));
        if let Some(length) = prop_f32(props, "max_length")? {
            textbox.set_max_length(length.max(0.0) as usize);
        }
        if let Some(secret) = prop_value(props, "secret") {
            textbox.set_secret(to_bool(secret, "secret")?);
        }
        if let Some(placeholder) = prop_text(props, "placeholder")? {
            textbox.placeholder = placeholder;
        }
        if let Some(label) = prop_text(props, "button")? {
            textbox.set_button(label);
        }
        if let Some(side) = prop_text(props, "button_side")? {
            textbox.set_button_on_right(live::button_side(&side)?);
        }
        if let Some(width) = prop_f32(props, "button_width")? {
            textbox.set_button_width(width);
        }
        // The art the box is drawn with is the one the layout names, the one the skin's region has (C# `Style`).
        let region = self.region_of("textbox", props)?;
        textbox.set_style(&region);
        self.finish_in("textbox", textbox, props)
    }

    fn make_color_picker(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.color_picker",
            props,
            &["color", "show_alpha", "show_intensity", "intensity"],
            true,
        )?;
        let color = match prop_value(props, "color") {
            Some(value) => to_color(value, "color")?,
            None => Color::WHITE,
        };
        let mut picker = ColorPicker::new(color);
        if let Some(value) = prop_value(props, "show_alpha") {
            picker.show_alpha = to_bool(value, "show_alpha")?;
        }
        if let Some(value) = prop_f32(props, "intensity")? {
            picker.set_intensity(value);
        }
        if let Some(value) = prop_value(props, "show_intensity") {
            picker.show_intensity = to_bool(value, "show_intensity")?;
        }
        self.finish(picker, props)
    }

    // ---- containers -----------------------------------------------------------------------------------------

    fn make_panel(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.panel", props, PANEL_KEYS, true)?;
        let mut panel = Panel::new();
        apply_panel_props(&mut panel, props)?;
        let common = self.common_props(props)?;
        self.place_background(panel, common, props)
    }

    fn make_group(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.group", props, &[], true)?;
        self.finish(Group, props)
    }

    fn make_stack(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.stack",
            props,
            &[PANEL_KEYS, &["direction", "spacing", "stretch"]].concat(),
            true,
        )?;
        let mut panel = Panel::new();
        apply_panel_props(&mut panel, props)?;
        let mut direction = Direction::Vertical;
        let mut spacing = self.skin_spacing();
        let mut stretch = false;
        if let Some(value) = prop_value(props, "direction") {
            direction = parse_direction(value)?;
        }
        if let Some(value) = prop_f32(props, "spacing")? {
            spacing = value;
        }
        if let Some(value) = prop_value(props, "stretch") {
            stretch = to_bool(value, "stretch")?;
        }
        let mut common = self.common_props(props)?;
        common.style.layout = Layout::Stack {
            direction,
            spacing,
            stretch,
        };
        self.place_background(panel, common, props)
    }

    fn make_grid(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.grid",
            props,
            &[PANEL_KEYS, &["columns", "spacing"]].concat(),
            true,
        )?;
        let mut panel = Panel::new();
        apply_panel_props(&mut panel, props)?;
        let columns = match prop_f32(props, "columns")? {
            Some(columns) if columns >= 1.0 => columns as usize,
            Some(_) => return Err("columns must be at least 1".to_owned()),
            None => 1,
        };
        let spacing = match prop_f32(props, "spacing")? {
            Some(spacing) => spacing,
            None => self.skin_spacing(),
        };
        let mut common = self.common_props(props)?;
        common.style.layout = Layout::Grid { columns, spacing };
        self.place_background(panel, common, props)
    }

    fn make_scroll(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.scroll",
            props,
            &[
                PANEL_KEYS,
                &["wheel_step", "bar_width", "bar_gap", "fade", "offset"],
            ]
            .concat(),
            true,
        )?;
        let background = prop_text(props, "background")?.filter(|region| !region.is_empty());
        let mut scroll = ScrollPanel::new();
        apply_panel_props(&mut scroll.backdrop, props)?;
        if let Some(step) = prop_f32(props, "wheel_step")? {
            scroll.wheel_step = step.max(0.0);
        }
        if let Some(width) = prop_f32(props, "bar_width")? {
            scroll.bar_width = width.max(0.0);
        }
        if let Some(gap) = prop_f32(props, "bar_gap")? {
            scroll.bar_gap = gap.max(0.0);
        }
        if let Some(fade) = prop_f32(props, "fade")? {
            scroll.set_fade(fade);
        }
        // The panel holds the offset until its content is measured, then takes it.
        if let Some(offset) = prop_f32(props, "offset")? {
            scroll.set_offset(offset);
        }
        match background {
            Some(region) => {
                let common = self.common_props(props)?;
                self.place_in(&region, scroll, common)
            }
            None => self.finish(scroll, props),
        }
    }

    fn make_divider(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.divider",
            props,
            &["direction", "thickness", "color"],
            true,
        )?;
        let mut divider = Divider::new();
        if let Some(value) = prop_value(props, "direction") {
            divider.orientation = parse_orientation(value)?;
        }
        if let Some(thickness) = prop_f32(props, "thickness")? {
            divider.thickness = thickness.max(0.0);
        }
        if let Some(value) = prop_value(props, "color") {
            divider.color = Some(to_color(value, "color")?);
        }
        self.finish(divider, props)
    }

    fn make_spacer(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.spacer", props, &["space"], true)?;
        let space = match prop_value(props, "space") {
            Some(value) => to_vec2(value, "space")?,
            None => Vec2::splat(self.skin_spacing()),
        };
        self.finish(Spacer::new(space.x, space.y), props)
    }

    fn make_menu_bar(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.menu_bar", props, &["text_scale"], true)?;
        let mut bar = MenuBar::new();
        bar.set_text_scale(
            self.text_px(14.0, prop_f32(props, "text_scale")?.unwrap_or_default()) / 14.0,
        );
        self.finish(bar, props)
    }

    fn make_status_bar(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.status_bar",
            props,
            &["color", "text_color", "text_scale"],
            true,
        )?;
        let mut bar = StatusBar::new();
        if let Some(value) = prop_value(props, "color") {
            bar.color = Some(to_color(value, "color")?);
        }
        if let Some(value) = prop_value(props, "text_color") {
            bar.text_color = Some(to_color(value, "text_color")?);
        }
        bar.text_scale = self.explicit_scale(props, 14.0)?;
        self.finish(bar, props)
    }

    fn make_title_bar(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.title_bar",
            props,
            &[
                "title",
                "caption",
                "icon",
                "icon_file",
                "pixel_sized",
                "icon_color",
                "proxy_path",
                "proxy_icon",
                "proxy_icon_color",
                "document_modified",
                "window_buttons",
                "height",
                "text_scale",
                "spacing",
                "stretch",
            ],
            true,
        )?;
        let mut bar = TitleBar::new(prop_text(props, "title")?.unwrap_or_default());
        if let Some(value) = prop_value(props, "pixel_sized") {
            bar.pixel_sized = to_bool(value, "pixel_sized")?;
        }
        if let Some(file) = prop_text(props, "icon_file")? {
            bar = bar.with_icon_file(file);
            self.load_title_icon(&mut bar)?;
        }
        if let Some(path) = prop_text(props, "proxy_path")? {
            bar.proxy_path = path;
        }
        if let Some(icon) = prop_text(props, "proxy_icon")? {
            bar.proxy_icon = resolve_icon_text(&icon);
        }
        if let Some(color) = prop_value(props, "proxy_icon_color") {
            bar.proxy_icon_color = Some(to_color(color, "proxy_icon_color")?);
        }
        if let Some(value) = prop_value(props, "document_modified") {
            bar.document_modified = to_bool(value, "document_modified")?;
        }
        if let Some(caption) = prop_text(props, "caption")? {
            bar.caption = caption;
        }
        if let Some(icon) = prop_text(props, "icon")? {
            bar = bar.with_icon(resolve_icon_text(&icon));
        }
        if let Some(value) = prop_value(props, "icon_color") {
            let color = to_color(value, "icon_color")?;
            bar.icon_color = (color.a > 0.0).then_some(color);
        }
        if let Some(value) = prop_value(props, "window_buttons") {
            bar.window_buttons = to_bool(value, "window_buttons")?;
        }
        if let Some(height) = prop_f32(props, "height")? {
            bar.height = height.max(0.0);
        }
        bar.text_scale =
            self.text_px(14.0, prop_f32(props, "text_scale")?.unwrap_or_default()) / 14.0;
        // What is put in the bar is laid out in a row, the gap and stretch of a stack panel.
        let mut common = self.common_props(props)?;
        common.style.layout = Layout::Stack {
            direction: Direction::Horizontal,
            spacing: prop_f32(props, "spacing")?
                .filter(|gap| *gap >= 0.)
                .unwrap_or_else(|| self.skin_spacing()),
            stretch: match prop_value(props, "stretch") {
                Some(value) => to_bool(value, "stretch")?,
                None => false,
            },
        };
        self.place(bar, common)
    }

    // ---- choices and data -----------------------------------------------------------------------------------

    fn make_list(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.list",
            props,
            &[
                "items",
                "index",
                "value",
                "rows",
                "text_scale",
                "row_height",
                "style",
            ],
            true,
        )?;
        let mut list = ListBox::<String>::default();
        let items = prop_texts(props, "items")?.unwrap_or_default();
        list.text_size = self.text_px(text::NAME, prop_f32(props, "text_scale")?.unwrap_or_default());
        list.set_items(items.clone());
        if let Some(height) = prop_f32(props, "row_height")? {
            list.set_row_height(height.max(1.0));
        }
        if let Some(index) = chosen_index(props, &items)? {
            list.select_only(index);
        }
        let mut common = self.common_props(props)?;
        if let Some(rows) = prop_f32(props, "rows")? {
            // A list that is not given a height is as tall as the rows it was asked to show.
            if common.style.size.y == 0.0 {
                common.style.size.y = rows.max(1.0).floor() * list.row_height();
            }
        }
        let region = self.region_of("list", props)?;
        self.place_in(&region, list, common)
    }

    /// `options` (or `items`) are the choices, `index` or `value` the one that is chosen to begin with.
    fn make_dropdown(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.dropdown",
            props,
            &[
                "options",
                "items",
                "index",
                "value",
                "style",
                "text_scale",
                "max_rows",
            ],
            true,
        )?;
        let options = options_of(props)?;
        let mut dropdown = Dropdown::<String>::new(options.clone());
        dropdown.text_size = self.text_px(text::NAME, prop_f32(props, "text_scale")?.unwrap_or_default());
        if let Some(rows) = prop_f32(props, "max_rows")? {
            dropdown.set_max_rows(rows.max(1.0) as usize);
        }
        if let Some(index) = chosen_index(props, &options)? {
            dropdown.set_selected(index);
        }
        self.finish_in("dropdown", dropdown, props)
    }

    /// A control that steps through `options` with arrows: `compositor.selector({ options: [...], value: "b" })`.
    fn make_selector(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.selector",
            props,
            &["options", "items", "index", "value", "text_scale", "style"],
            true,
        )?;
        let options = options_of(props)?;
        let mut selector = Selector::new(options.clone());
        if let Some(index) = chosen_index(props, &options)? {
            selector.set_index(index);
        }
        selector.text_scale =
            self.text_px(14.0, prop_f32(props, "text_scale")?.unwrap_or_default()) / 14.0;
        self.finish_in("selector", selector, props)
    }

    fn make_number_box(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.number_box",
            props,
            &[
                "value",
                "step",
                "drag_step",
                "style",
                "precision",
                "empty",
                "allow_decimals",
                "is_integer",
                "min",
                "max",
            ],
            true,
        )?;
        let mut number = NumericBox::new(f64::from(prop_f32(props, "value")?.unwrap_or(0.0)));
        number.min = prop_f32(props, "min")?
            .map(f64::from)
            .unwrap_or(f64::NEG_INFINITY);
        number.max = prop_f32(props, "max")?
            .map(f64::from)
            .unwrap_or(f64::INFINITY);
        if number.min > number.max {
            return Err("Minimum exceeds maximum".into());
        }
        for (key, value) in props.unwrap_or_default() {
            if !matches!(key.as_str(), "value" | "min" | "max" | "empty") {
                properties::set_number(&mut number, key, value)?;
            }
        }
        number.set_value(number.value);
        if let Some(v) = prop_value(props, "empty") {
            number.set_empty(to_bool(v, "empty")?);
        }
        let region = self.region_of("textbox", props)?;
        number.set_style(&region);
        self.finish_in("textbox", number, props)
    }

    /// `compositor.tabs({ tabs: ["Files", "Search"], selected: 0 })`. What goes inside is the children, which
    /// the panel shows for the tab that is selected.
    fn make_tabs(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.tabs",
            props,
            &[
                "tabs",
                "template",
                "prev_hint",
                "next_hint",
                "selected",
                "text_scale",
                "header_height",
                "header_align",
                "spacing",
                "tab_padding",
                "accent",
                "color",
            ],
            true,
        )?;
        let mut tabs = TabPanel::new().with_tabs(prop_texts(props, "tabs")?.unwrap_or_default());
        tabs.text_scale = self.explicit_scale(props, 14.0)?;
        if let Some(template) = prop_text(props, "template")? {
            tabs.set_template(template);
        }
        tabs.prev_hint = prop_text(props, "prev_hint")?.unwrap_or_default();
        tabs.next_hint = prop_text(props, "next_hint")?.unwrap_or_default();
        if let Some(height) = prop_f32(props, "header_height")? {
            tabs.header_height = height.max(0.0);
        }
        if let Some(value) = prop_value(props, "header_align") {
            tabs.header_align = parse_origin(value, "header_align")?;
        }
        if let Some(spacing) = prop_f32(props, "spacing")? {
            tabs.spacing = spacing.max(0.0);
        }
        if let Some(padding) = prop_f32(props, "tab_padding")? {
            tabs.tab_padding = padding.max(0.0);
        }
        if let Some(value) = prop_value(props, "accent") {
            tabs.accent = Some(to_color(value, "accent")?);
        }
        if let Some(value) = prop_value(props, "color") {
            tabs.color = Some(to_color(value, "color")?);
        }

        if let Some(index) = prop_f32(props, "selected")? {
            if index >= 0.0 {
                tabs.select(index as usize);
            }
        }
        let region = self.region_of("tabs", props)?;
        self.place_in(&region, tabs, self.common_props(props)?)
    }

    fn make_collapsible(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.collapsible",
            props,
            &[
                PANEL_KEYS,
                &[
                    "title",
                    "expanded",
                    "collapse_time",
                    "header_height",
                    "text_scale",
                    "title_color",
                    "style",
                    "spacing",
                    "stretch",
                ],
            ]
            .concat(),
            true,
        )?;
        let mut collapsible = Collapsible::new(prop_text(props, "title")?.unwrap_or_default());
        if let Some(value) = prop_value(props, "expanded") {
            collapsible.set_expanded(to_bool(value, "expanded")?);
        }
        if let Some(time) = prop_f32(props, "collapse_time")? {
            collapsible.collapse_time = time.max(0.0);
        }
        if let Some(height) = prop_f32(props, "header_height")? {
            collapsible.header_height = height.max(0.0);
        }
        collapsible.text_scale = self.explicit_scale(props, 14.0)?;
        if let Some(value) = prop_value(props, "title_color") {
            collapsible.title_color = Some(to_color(value, "title_color")?);
        }
        apply_panel_props(&mut collapsible.backdrop, props)?;
        let mut common = self.common_props(props)?;
        common.style.layout = Layout::Stack {
            direction: Direction::Vertical,
            spacing: prop_f32(props, "spacing")?.unwrap_or(0.0),
            stretch: match prop_value(props, "stretch") {
                Some(value) => to_bool(value, "stretch")?,
                None => false,
            },
        };
        let region = match prop_text(props, "background")?.filter(|region| !region.is_empty()) {
            Some(region) => region,
            None => self.region_of("collapsible", props)?,
        };
        self.place_in(&region, collapsible, common)
    }

    /// `columns` is a list of titles or of `{ id, title, width }` objects, `rows` a list of lists of cells.
    fn make_table(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.table",
            props,
            &[
                "columns",
                "rows",
                "row_height",
                "text_scale",
                "freeze_first",
            ],
            true,
        )?;
        let mut columns = Vec::new();
        if let Some(items) = prop_array(props, "columns") {
            for (index, item) in items.iter().enumerate() {
                columns.push(parse_column(item, index)?);
            }
        }
        let mut rows: Vec<Vec<String>> = Vec::new();
        if let Some(items) = prop_array(props, "rows") {
            for item in items {
                let Value::Array(cells) = item else {
                    return Err("rows must be a list of lists of cells".to_owned());
                };
                rows.push(
                    cells
                        .iter()
                        .map(|cell| to_text(cell, "rows"))
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
        }
        let mut table = Table::<Vec<String>>::new(columns, rows);
        table.set_text_scale(self.relative_text_scale(
            13.0,
            13.0,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        ));
        // C# freezes the first column unless told not to.
        table.set_freeze_first(match prop_value(props, "freeze_first") {
            Some(value) => to_bool(value, "freeze_first")?,
            None => true,
        });
        if let Some(height) = prop_f32(props, "row_height")? {
            table.set_row_height(height.max(1.0));
        }
        self.finish(table, props)
    }

    fn make_form(&mut self, props: Props<'_>) -> Result<Value, String> {
        reject(
            "compositor.form",
            props,
            &[(
                "get",
                "nothing: get is a function the C# component has, call compositor.form_get(form, key)",
            )],
        )?;
        check_props(
            "compositor.form",
            props,
            &[
                "caption_width",
                "row_width",
                "fields",
                "values",
                "text_scale",
            ],
            true,
        )?;
        let mut form = FormPanel::new();
        form.set_text_scale(self.relative_text_scale(
            14.0,
            13.0,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        ));
        if let Some(fields) = prop_array(props, "fields") {
            form.set_fields(
                fields
                    .iter()
                    .map(live::form_field)
                    .collect::<Result<_, _>>()?,
            );
        } else if prop_value(props, "fields").is_some() {
            return Err("the fields of a form are a list of objects.".to_owned());
        }
        if let Some(values) = prop_value(props, "values") {
            let Value::Object(entries) = values else {
                return Err("the values of a form are an object, a key a field.".to_owned());
            };
            let mut set = BTreeMap::new();
            for (key, value) in entries {
                let kind = form
                    .fields()
                    .iter()
                    .find(|f| f.key == *key)
                    .map(|f| &f.kind);
                set.insert(key.clone(), live::form_value_of(kind, key, value)?);
            }
            form.set_values(set);
        }
        if let Some(width) = prop_f32(props, "caption_width")? {
            form.set_caption_width(width.max(0.0));
        }
        if let Some(width) = prop_f32(props, "row_width")? {
            form.set_row_width(width.max(0.0));
        }
        self.finish(form, props)
    }

    // ---- includes -------------------------------------------------------------------------------------------

    /// `compositor.add_page(tabs, title)`: makes a page of the tab panel out of the template it names, with a
    /// tab called `title`, and hands back the page. The template is read through the layout's include resolver,
    /// as `panels::add_tab_page` does for a program, and must make exactly one page.
    fn add_page(&mut self, args: &[Value]) -> Result<Value, String> {
        let [tabs, title] = args else {
            return Err("compositor.add_page expects a tab panel and a title.".to_owned());
        };
        let tabs = self.resolve_widget(tabs, "tabs")?;
        let title = to_text(title, "title")?;
        let template = control_mut::<TabPanel>(self.ui, tabs)
            .map_err(|_| "compositor.add_page needs a tab panel".to_owned())?
            .template()
            .to_owned();
        if template.is_empty() {
            return Err(
                "A tab panel has pages added to it but doesn't say what from, it needs a template."
                    .to_owned(),
            );
        }
        if self.include_depth >= MAX_INCLUDE_DEPTH {
            return Err(format!(
                "compositor.add_page exceeded max depth ({MAX_INCLUDE_DEPTH}) while adding '{template}'"
            ));
        }
        let key = normalize_include_key(&template);
        if self.include_stack.contains(&key) {
            return Err(format!(
                "compositor.add_page cycle detected for '{template}'"
            ));
        }
        let source = {
            let shared = self.include_resolver.clone().ok_or_else(|| {
                "compositor.add_page needs a layout resolver callback to read the template"
                    .to_owned()
            })?;
            let mut resolver = shared.borrow_mut();
            (**resolver)(&template)?
        };
        self.save_control(tabs);
        let before = self.ui.children(tabs).map_or(0, <[WidgetId]>::len);
        let widgets_before = self.widgets.len();
        let parent = self.default_parent.replace(tabs);
        self.include_depth += 1;
        self.include_stack.insert(key.clone());
        let result = self.run_include(&source);
        self.include_stack.remove(&key);
        self.include_depth -= 1;
        self.default_parent = parent;
        let after = self.ui.children(tabs).map_or(0, <[WidgetId]>::len);
        let made = after.saturating_sub(before);
        if result.is_err() || made != 1 {
            // Nothing is left behind: what the template made is taken down again.
            let made_ids: Vec<WidgetId> = self
                .ui
                .children(tabs)
                .map(|all| all[before.min(all.len())..].to_vec())
                .unwrap_or_default();
            for id in made_ids.iter().rev() {
                self.ui.remove(*id);
            }
            self.widgets.retain(|id| !made_ids.contains(id));
            self.created.retain(|id| !made_ids.contains(id));
            self.roots.retain(|id| !made_ids.contains(id));
            result?;
            return Err(format!(
                "A tab page's template makes one page, '{template}' made {made}."
            ));
        }
        let page = self.ui.children(tabs).and_then(|all| all.last().copied());
        if let Ok(panel) = control_mut::<TabPanel>(self.ui, tabs) {
            panel.name_unnamed_pages(before);
            panel.add_tab(title);
        }
        crate::panels::sync_tab_pages(self.ui, tabs);
        let _ = widgets_before;
        let page = page.ok_or("The tab page was not made")?;
        let index = self
            .widgets
            .iter()
            .position(|id| *id == page)
            .ok_or("The tab page is not a widget of this layout")?;
        Ok(widget_handle(self.scope, index))
    }

    fn include(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.include", props, &["file"], false)?;
        let Some(file) = prop_text(props, "file")? else {
            return Err("compositor.include expects an object with file: \"path.hor\"".to_owned());
        };
        if self.include_depth >= MAX_INCLUDE_DEPTH {
            return Err(format!(
                "compositor.include exceeded max depth ({MAX_INCLUDE_DEPTH}) while including '{file}'"
            ));
        }
        let key = normalize_include_key(&file);
        if self.include_stack.contains(&key) {
            return Err(format!("compositor.include cycle detected for '{file}'"));
        }
        let source = {
            let shared = self
                .include_resolver
                .clone()
                .ok_or_else(|| "compositor.include needs a layout resolver callback".to_owned())?;
            let mut resolver = shared.borrow_mut();
            (**resolver)(&file)?
        };

        self.include_depth += 1;
        self.include_stack.insert(key.clone());
        let result = self.run_include(&source);
        self.include_stack.remove(&key);
        self.include_depth -= 1;
        result.map(|()| Value::Null)
    }

    /// Runs an included source against the same UI, so what it makes joins the widgets, roots and layers of this one.
    fn run_include(&mut self, source: &str) -> Result<(), String> {
        // The included script has a runtime of its own. It is kept in the layout, in the slot its index names, so
        // a function it hands a handler can still be called after the load.
        let slot = self.included.len() + 1;
        self.included.push(Runtime::new());
        let mut runtime = Runtime::new();
        let (outcome, widgets, roots, layers, handlers, included, closed, hidden_layers) = {
            let mut child = LayoutHost::new(
                &mut *self.ui,
                self.include_resolver.clone(),
                self.include_stack.clone(),
                self.include_depth,
            );
            child.saved_handlers = self.saved_handlers.take();
            child.saved = std::mem::take(&mut self.saved);
            child.saved_layers = self.saved_layers.take();
            child.scope = self.scope;
            child.default_parent = self.default_parent;
            child.widgets = std::mem::take(&mut self.widgets);
            child.roots = std::mem::take(&mut self.roots);
            child.layers = std::mem::take(&mut self.layers);
            child.handlers = std::mem::take(&mut self.handlers);
            child.included = std::mem::take(&mut self.included);
            child.design = self.design;
            child.hidden_layers = std::mem::take(&mut self.hidden_layers);
            child.skin = self.skin.clone();
            child.assets = self.assets.clone();
            child.kinds = self.kinds.clone();
            child.host_kinds = std::mem::take(&mut self.host_kinds);
            child.runtime_index = slot;
            child.keep_functions = self.keep_functions;
            let outcome = run_script(&mut runtime, source, &mut child);
            self.design = child.design;
            self.tooltips.append(&mut child.tooltips);
            self.created.append(&mut child.created);
            self.saved_handlers = child.saved_handlers;
            self.saved = child.saved;
            self.saved_layers = child.saved_layers;
            (
                outcome,
                child.widgets,
                child.roots,
                child.layers,
                child.handlers,
                child.included,
                child.closed,
                child.hidden_layers,
            )
        };
        self.widgets = widgets;
        self.roots = roots;
        self.layers = layers;
        self.handlers = handlers;
        self.included = included;
        self.closed |= closed;
        self.hidden_layers = hidden_layers;
        self.included[slot - 1] = runtime;
        let vars = outcome?;
        self.bind_named_vars(&vars);
        Ok(())
    }

    // ---- placing widgets ------------------------------------------------------------------------------------

    /// Puts a widget in the tree with the layout properties of its object.
    fn finish<W: crate::Widget + 'static>(
        &mut self,
        widget: W,
        props: Props<'_>,
    ) -> Result<Value, String> {
        let common = self.common_props(props)?;
        self.place(widget, common)
    }

    /// [`finish`](Self::finish) for a control the skin has art for: with a skin, one that names `region`
    /// is put in a [`SkinnedSurface`] so it is painted with that art in the state it is in.
    fn finish_in<W: crate::Widget + 'static>(
        &mut self,
        region: &str,
        widget: W,
        props: Props<'_>,
    ) -> Result<Value, String> {
        let common = self.common_props(props)?;
        let region = self.region_of(region, props)?;
        let selected = match prop_value(props, "selected") {
            Some(value) => to_bool(value, "selected")?,
            None => false,
        };
        if selected {
            return self.place_with(&region, widget, common, SkinState::Selected);
        }
        self.place_in(&region, widget, common)
    }

    /// The art a component is drawn with: the `style` a script names, or the one its kind has.
    fn region_of(&self, default: &str, props: Props<'_>) -> Result<String, String> {
        Ok(prop_text(props, "style")?
            .map(|style| style.trim().to_owned())
            .filter(|style| !style.is_empty())
            .unwrap_or_else(|| default.to_owned()))
    }

    /// A panel with the skin's art for its `background` where the skin has some. It is wrapped only then, since
    /// code that looks for a [`Panel`] in the UI finds a plain one.
    fn place_background(
        &mut self,
        panel: Panel,
        common: CommonProps,
        props: Props<'_>,
    ) -> Result<Value, String> {
        match prop_text(props, "background")?.filter(|region| !region.is_empty()) {
            Some(region) => self.place_in(&region, panel, common),
            None => self.place(panel, common),
        }
    }

    /// [`place`](Self::place) in the skin's art for `region`, where it has some.
    fn place_in<W: crate::Widget + 'static>(
        &mut self,
        region: &str,
        widget: W,
        common: CommonProps,
    ) -> Result<Value, String> {
        self.place_with(region, widget, common, SkinState::Normal)
    }

    fn place_with<W: crate::Widget + 'static>(
        &mut self,
        region: &str,
        widget: W,
        common: CommonProps,
        state: SkinState,
    ) -> Result<Value, String> {
        let skin = self.skin.clone().filter(|skin| {
            skin.renderer()
                .region(region, crate::skin::SkinState::Normal)
                .is_some()
        });
        match skin {
            Some(skin) => {
                let surface: SkinnedSurface<W> = skin.surface(region, widget).state(state);
                self.place(surface, common)
            }
            None => self.place(widget, common),
        }
    }

    fn place<W: crate::Widget + 'static>(
        &mut self,
        widget: W,
        common: CommonProps,
    ) -> Result<Value, String> {
        let parent = common.parent.or(self.default_parent);
        let id = match parent {
            Some(parent) => self.ui.add_child(parent, widget),
            None => self.ui.add(widget),
        };
        self.adopt(id, parent, common)
    }

    /// A component of a kind the host made known: made by the host, then put on the layout like any other.
    fn make_host_kind(&mut self, kind: &str, props: Props<'_>) -> Result<Value, String> {
        let entry = self
            .kinds
            .as_ref()
            .and_then(|kinds| kinds.entry(kind))
            .ok_or_else(|| format!("unknown compositor function 'compositor.{kind}'"))?;
        check_props(
            &format!("compositor.{kind}"),
            props,
            &entry.accepted(),
            true,
        )?;
        let common = self.common_props(props)?;
        let parent = common.parent.or(self.default_parent);
        let id = entry.make(KindRequest {
            ui: &mut *self.ui,
            parent,
            props: props.unwrap_or(&[]),
        })?;
        self.host_kinds.push((id, kind.to_owned()));
        self.adopt(id, parent, common)
    }

    /// The host kind a widget is of, when the layout made it.
    fn host_kind_of(&self, id: WidgetId) -> Option<Rc<scripted::HostKind>> {
        let name = &self.host_kinds.iter().find(|(widget, _)| *widget == id)?.1;
        self.kinds.as_ref()?.entry(name)
    }

    /// Everything a component has once it is in the UI: its style, its handlers, the layer it is on.
    fn adopt(
        &mut self,
        id: WidgetId,
        parent: Option<WidgetId>,
        common: CommonProps,
    ) -> Result<Value, String> {
        // What no parent was named for is a root of the layout: the top of the tree, or the top of
        // the container an instantiated template goes into.
        if common.parent.is_none() {
            self.roots.push(id);
        }
        self.created.push(id);
        let mut style = common.style;
        share_line(self.ui, parent, &mut style);
        self.ui.set_style(id, style);
        if let Some(visible) = common.visible {
            self.ui.set_visible(id, visible);
        }
        if let Some(enabled) = common.enabled {
            self.ui.set_enabled(id, enabled);
        }
        if let Some(z) = common.z {
            // C# keeps the offset from the parent at zero or more.
            self.ui.set_z(id, z.max(0));
        }
        if let Some(text) = common.tooltip {
            self.ui.set_tooltip(id, Some(&text));
            self.tooltips.push((id, text));
        }
        if let Some(glass) = common.glass {
            self.ui.set_glass(id, Some(glass));
        }
        if let Some(preserve) = common.preserve_focus {
            self.ui.set_preserve_focus(id, preserve);
        }
        if let Some(layer) = common.layer {
            self.ui.set_layer(id, Some(&layer));
            self.layers.push((id, layer));
        }
        self.widgets.push(id);
        for (key, value) in &common.visuals {
            if key != "shown" {
                self.ui
                    .set_visual_property(id, key, visual_value(key, value)?)?;
            }
        }
        if let Some((_, value)) = common.visuals.iter().find(|(k, _)| k == "shown") {
            self.ui.show(id, to_bool(value, "shown")?, true);
        }
        if common.visuals.iter().any(|(k, _)| k == "intro") {
            let delay = parent
                .and_then(|p| {
                    let panel = read::<Panel>(self.ui, p)?;
                    Some(panel.stagger * self.ui.children(p)?.len().saturating_sub(1) as f32)
                })
                .unwrap_or_default();
            self.ui.play_intro(id, delay);
        }
        for (event, handler) in common.handlers {
            let event = self.event_for(id, event);
            self.observe_event(id, &event)?;
            if matches!(event, LayoutEvent::DrawingPointer | LayoutEvent::DrawingKey)
                && self.ui.get::<DrawingPanel>(id).is_none()
            {
                return Err(
                    "on_pointer and on_key are events of a drawing, which no other component raises."
                        .to_owned(),
                );
            }
            self.handlers.push(HandlerBinding {
                widget: id,
                event,
                handler,
            });
        }
        Ok(widget_handle(self.scope, self.widgets.len() - 1))
    }

    /// Gives every widget a script variable names that name, so `Ui::find("input")` finds `let input = ...`.
    fn bind_named_vars(&mut self, vars: &[(String, Value)]) {
        for (name, value) in vars {
            if name.is_empty() {
                continue;
            }
            if let Ok(id) = self.resolve_widget(value, name) {
                if self.ui.name(id).is_none() && self.ui.find(name).is_none() {
                    self.ui.set_name(id, name);
                }
            }
        }
    }

    fn common_props(&self, props: Props<'_>) -> Result<CommonProps, String> {
        let mut out = CommonProps {
            parent: None,
            style: Style::default(),
            visible: None,
            enabled: None,
            layer: None,
            z: None,
            glass: None,
            tooltip: None,
            preserve_focus: None,
            visuals: Vec::new(),
            handlers: Vec::new(),
        };
        let Some(obj) = props else {
            return Ok(out);
        };

        for (key, value) in obj {
            match key.as_str() {
                "parent" => out.parent = Some(self.resolve_widget(value, "parent")?),
                // The compositor uses y up. Rust layout and input use y down.
                "pos" => out.style.position = to_vec2(value, key)? * Vec2::new(1.0, -1.0),
                // The old name of `scale`, still read so old layouts load (C# `spr_scale`).
                "spr_scale" => out.visuals.push(("scale".to_owned(), value.clone())),
                key if Visual::handles(key) => out.visuals.push((key.to_owned(), value.clone())),
                "size" => out.style.size = to_vec2(value, key)?,
                "min_size" => out.style.min = to_vec2(value, key)?,
                "max_size" => out.style.max = to_vec2(value, key)?,
                "padding" => out.style.padding = to_insets(value, key)?,
                "anchor" => out.style.anchor = parse_origin(value, "anchor")?,
                "pivot" => out.style.pivot = Some(parse_origin(value, "pivot")?),
                "fill" => out.style.fill = parse_fill(value)?,
                "visible" => out.visible = Some(to_bool(value, key)?),
                "enabled" => out.enabled = Some(to_bool(value, key)?),
                "layer" => out.layer = Some(to_text(value, key)?.trim().to_owned()),
                "z" => out.z = Some(to_f32(value, key)?.round() as i32),
                "glass" => out.glass = parse_glass(value)?,
                "tooltip" => out.tooltip = Some(to_text(value, key)?),
                "preserve_focus" => out.preserve_focus = Some(to_bool(value, key)?),
                key if key.starts_with("on_") => {
                    let event = LayoutEvent::from_property(key)
                        .ok_or_else(|| format!("'{key}' is not an event a component has."))?;
                    out.handlers.push((event, self.handler_ref(key, value)?));
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// What an `on_*` property names: the name of a handler of the program or a function of the script.
    fn handler_ref(&self, key: &str, value: &Value) -> Result<HandlerRef, String> {
        match value {
            Value::String(name) if !name.trim().is_empty() => {
                Ok(HandlerRef::Name(name.trim().to_owned()))
            }
            Value::Function(function) => {
                if !self.keep_functions {
                    return Err(format!(
                        "{key} is a function, which only a ScriptedLayout keeps the script alive to call; \
                         load the layout with ScriptedLayout::load or name a handler: {key}: \"handler\"."
                    ));
                }
                if function.handle.is_none() {
                    return Err(format!(
                        "{key} is a function of the library, which can't be a handler; write func() {{ ... }}."
                    ));
                }
                Ok(HandlerRef::Function {
                    runtime: self.runtime_index,
                    function: value.clone(),
                })
            }
            _ => Err(format!(
                "{key} must be the name of a handler or a function."
            )),
        }
    }

    fn resolve_widget(&self, value: &Value, what: &str) -> Result<WidgetId, String> {
        let (scope, index) = value
            .get(horizon_hidl::HANDLE_KEY)
            .and_then(Value::as_str)
            .and_then(|token| token.split_once(':'))
            .ok_or_else(|| format!("{what} must be a widget reference"))?;
        if scope.parse::<u64>().ok() != Some(self.scope) {
            return Err(format!("{what} belongs to another layout"));
        }
        index
            .parse::<usize>()
            .ok()
            .and_then(|i| self.widgets.get(i))
            .copied()
            .filter(|id| self.ui.is_alive(*id))
            .ok_or_else(|| format!("{what} refers to a removed widget"))
    }
}

/// The properties of a panel, which a stack and a grid are too.
const PANEL_KEYS: &[&str] = &[
    "background",
    "surface_role",
    "color",
    "radius",
    "outline",
    "inset",
    "clip",
    "stagger",
    "template",
    "preview_count",
];

fn normalize_include_key(path: &str) -> String {
    // Normalize separators/relative segments lexically for cycle detection only.
    // No filesystem access here.
    let mut parts: Vec<String> = Vec::new();
    let replaced = path.replace('\\', "/");
    for part in Path::new(&replaced).components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => parts.push(s.to_string_lossy().to_string()),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                parts.push(part.as_os_str().to_string_lossy().to_string())
            }
        }
    }
    parts.join("/").to_ascii_lowercase()
}

/// A loaded layout instance: named parts (script variables / explicit names) and root widgets.
#[derive(Clone, Debug, Default)]
pub struct UiLayout {
    pub path: String,
    pub roots: Vec<WidgetId>,
    pub parts: BTreeMap<String, WidgetId>,
    /// The screen the layout said it was made for (`compositor.design`) and how it fits another one.
    pub design: Option<(Vec2, UiFit)>,
    /// The layers the layout starts with hidden (`compositor.hidden_layers`).
    pub hidden_layers: Vec<String>,
    /// The layer each widget that named one is on.
    pub layers: Vec<(WidgetId, String)>,
    /// What the `on_*` properties of its widgets named.
    pub handlers: Vec<HandlerBinding>,
    /// The tooltip each widget that named one has.
    pub tooltips: Vec<(WidgetId, String)>,
}

impl UiLayout {
    pub fn load(ui: &mut Ui, source: &str, path: impl Into<String>) -> Result<Self, String> {
        Self::load_with_resolver(ui, source, path, None)
    }

    pub fn load_with_resolver(
        ui: &mut Ui,
        source: &str,
        path: impl Into<String>,
        resolver: Option<&mut IncludeResolver<'_>>,
    ) -> Result<Self, String> {
        let mut host = LayoutHost::new(ui, share(resolver), BTreeSet::new(), 0);
        let vars = run_script_or_undo(&mut Runtime::new(), source, &mut host)?;
        Ok(Self::finished(host, &vars, path.into()))
    }

    /// [`load_with_resolver`](Self::load_with_resolver) with a skin: the controls it has art for are painted with it.
    pub fn load_skinned(
        ui: &mut Ui,
        source: &str,
        path: impl Into<String>,
        skin: &Skin,
        resolver: Option<&mut IncludeResolver<'_>>,
    ) -> Result<Self, String> {
        let mut host = LayoutHost::new(ui, share(resolver), BTreeSet::new(), 0);
        host.skin = Some(skin.clone());
        let vars = run_script_or_undo(&mut Runtime::new(), source, &mut host)?;
        Ok(Self::finished(host, &vars, path.into()))
    }

    fn finished(mut host: LayoutHost<'_, '_, '_>, vars: &[(String, Value)], path: String) -> Self {
        host.bind_named_vars(vars);
        let mut parts = BTreeMap::new();
        for (name, value) in vars {
            if let Ok(id) = host.resolve_widget(value, name) {
                parts.insert(name.clone(), id);
            }
        }
        Self {
            path,
            roots: host.roots,
            parts,
            design: host.design,
            hidden_layers: host.hidden_layers,
            layers: host.layers,
            handlers: host.handlers,
            tooltips: host.tooltips,
        }
    }

    pub fn get(&self, name: &str) -> Option<WidgetId> {
        self.parts.get(name).copied()
    }

    /// Hands the module what the layout said about itself that a [`Ui`] does not keep: the screen it
    /// was designed for, the layers its widgets are on and the layers that start hidden.
    pub fn apply(&self, module: &mut UiModule) {
        if let Some((size, fit)) = self.design {
            module.design_size = Some(size);
            module.fit = fit;
        }
        for (id, layer) in &self.layers {
            module.set_layer(*id, layer);
        }
        for layer in &self.hidden_layers {
            module.set_layer_visible(layer, false);
        }
    }

    /// Hands the compositor the tooltips the layout's widgets named, for the module they are in.
    pub fn apply_tooltips(
        &self,
        compositor: &mut crate::compositor::UiCompositor,
        module: crate::compositor::ModuleId,
    ) {
        for (widget, text) in &self.tooltips {
            if let Some(m) = compositor.module_mut(module)
                && m.ui.tooltip(*widget).is_none()
            {
                m.ui.set_tooltip(*widget, Some(text));
            }
        }
    }

    /// Instantiates a template source as children of parent.
    /// No hidden global state; caller provides template source/resolver.
    pub fn instantiate(
        &self,
        ui: &mut Ui,
        template_source: &str,
        parent: Option<WidgetId>,
        resolver: Option<&mut IncludeResolver<'_>>,
    ) -> Result<Self, String> {
        let mut host = LayoutHost::new(ui, share(resolver), BTreeSet::new(), 0);
        host.default_parent = parent;
        let vars = run_script_or_undo(&mut Runtime::new(), template_source, &mut host)?;
        Ok(Self::finished(host, &vars, String::new()))
    }

    /// Populate: creates count instances from template source under container.
    /// Caller owns state; no hidden global cache. Returns created layouts in order.
    pub fn populate(
        &self,
        ui: &mut Ui,
        container: WidgetId,
        template_source: &str,
        count: usize,
        mut resolver: Option<&mut IncludeResolver<'_>>,
    ) -> Result<Vec<Self>, String> {
        let mut items: Vec<Self> = Vec::with_capacity(count);
        let layers: Vec<_> = ui.hidden_layers().map(str::to_owned).collect();
        for _ in 0..count {
            match self.instantiate(
                ui,
                template_source,
                Some(container),
                resolver.as_deref_mut(),
            ) {
                Ok(item) => items.push(item),
                Err(error) => {
                    for root in items.into_iter().rev().flat_map(|item| item.roots) {
                        ui.remove(root);
                    }
                    ui.set_hidden_layers(layers);
                    return Err(error);
                }
            }
        }
        Ok(items)
    }

    /// Bind: reconciles the instances in `existing` with `data` by index. Instances are reused when they
    /// exist, made from the template when they are missing, and the widgets of ones that are no longer
    /// wanted are removed from the UI. `fill` is called for each item with its instance.
    #[allow(clippy::too_many_arguments)]
    pub fn bind<T, F>(
        &self,
        ui: &mut Ui,
        container: WidgetId,
        data: &[T],
        template_source: &str,
        mut resolver: Option<&mut IncludeResolver<'_>>,
        existing: &mut Vec<Self>,
        mut fill: F,
    ) -> Result<(), String>
    where
        F: FnMut(&mut Ui, &Self, &T, usize),
    {
        while existing.len() > data.len() {
            if let Some(extra) = existing.pop() {
                for root in extra.roots {
                    ui.remove(root);
                }
            }
        }
        if existing.len() < data.len() {
            existing.extend(self.populate(
                ui,
                container,
                template_source,
                data.len() - existing.len(),
                resolver.take(),
            )?);
        }
        for (i, item) in data.iter().enumerate() {
            fill(ui, &existing[i], item, i);
        }
        Ok(())
    }
}

/// What a title bar with no icon file is given to clear its image with: it reads nothing.
struct NothingToRead;

impl AssetResolver for NothingToRead {
    fn read(&self, _path: &str) -> Option<Vec<u8>> {
        None
    }
}

fn resolve_icon_text(icon: &str) -> String {
    let trimmed = icon.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // If it's already a single glyph / codepoint string, keep it.
    let mut chars = trimmed.chars();
    let first = chars.next();
    let second = chars.next();
    if let (Some(ch), None) = (first, second) {
        return ch.to_string();
    }
    // Try codicon name lookup (e.g. "notebook", "git-branch").
    if let Some(ch) = crate::display::codicon_char(trimmed) {
        return ch.to_string();
    }
    trimmed.to_string()
}

fn apply_panel_props(panel: &mut Panel, props: Props<'_>) -> Result<(), String> {
    let Some(obj) = props else {
        return Ok(());
    };
    for (key, value) in obj {
        match key.as_str() {
            "color" => panel.color = Some(to_color(value, key)?),
            "radius" => panel.radius = to_f32(value, key)?.max(0.0),
            "outline" => {
                let outline = to_color(value, key)?;
                panel.outline = (outline.a > 0.0).then_some(outline);
            }
            "inset" => panel.inset = to_f32(value, key)?.max(0.0),
            "clip" => panel.clip = to_bool(value, key)?,
            "stagger" => panel.stagger = to_f32(value, key)?.max(0.0),
            "template" => panel.template = to_text(value, key)?,
            "surface_role" => panel.surface = parse_surface_role(value)?,
            "preview_count" => panel.preview_count = to_f32(value, key)?.max(0.0) as usize,
            "preserve_focus" => panel.preserve_focus = to_bool(value, key)?,
            _ => {}
        }
    }
    Ok(())
}

/// The choices of a dropdown or a selector: `options`, which `items` is the older name for.
fn options_of(props: Props<'_>) -> Result<Vec<String>, String> {
    Ok(prop_texts(props, "options")?
        .or(prop_texts(props, "items")?)
        .unwrap_or_default())
}

/// The choice a script made: a `value` that is one of the options, or an `index`.
fn chosen_index(props: Props<'_>, options: &[String]) -> Result<Option<usize>, String> {
    if let Some(value) = prop_value(props, "value") {
        let wanted = to_text(value, "value")?;
        return options
            .iter()
            .position(|option| *option == wanted)
            .map(Some)
            .ok_or_else(|| format!("value '{wanted}' is not one of the options."));
    }
    match prop_f32(props, "index")? {
        Some(index) if index >= 0.0 && (index as usize) < options.len() => Ok(Some(index as usize)),
        _ => Ok(None),
    }
}

/// `glass: 12` blurs what is behind by 12, `glass: true` is the frosted default, `glass: false` or 0 is none, and
/// an object sets `blur`, `clarity`, `bend`, `opacity`, `radius` and `tint`.
fn parse_glass(value: &Value) -> Result<Option<GlassParams>, String> {
    let mut glass = GlassParams::default();
    match value {
        Value::Bool(false) | Value::Null => return Ok(None),
        Value::Bool(true) => {}
        Value::Number(blur) => {
            if *blur <= 0.0 {
                return Ok(None);
            }
            glass.blur = *blur as f32;
        }
        Value::Object(entries) => {
            for (key, entry) in entries {
                match key.as_str() {
                    "blur" => glass.blur = to_f32(entry, key)?.max(0.0),
                    "clarity" => glass.clarity = to_f32(entry, key)?.clamp(0.0, 1.0),
                    "bend" => glass.bend = to_f32(entry, key)?.max(0.0),
                    "opacity" => glass.opacity = to_f32(entry, key)?.clamp(0.0, 1.0),
                    "radius" => glass.radius = to_f32(entry, key)?.max(0.0),
                    "tint" => glass.tint = to_color(entry, key)?,
                    other => {
                        return Err(format!("glass has no property called '{other}'."));
                    }
                }
            }
        }
        _ => {
            return Err("glass must be a blur, true, false or an object.".to_owned());
        }
    }
    Ok(Some(glass))
}

/// The surface a panel is drawn as, by the name a script gives it (`"raised"`, `"accent_tint"`).
/// A surface role by name as C# `UIScript.ToEnum<UISurfaceRole>` reads it: any case, with or without the underscores.
/// `none` is no role.
fn parse_surface_role(value: &Value) -> Result<Option<SurfaceRole>, String> {
    let name = to_text(value, "surface_role")?;
    SurfaceRole::from_name(&name).ok_or_else(|| {
        let names: Vec<&str> = SurfaceRole::ALL.iter().map(|role| role.name()).collect();
        format!("surface_role has to be one of: none, {}.", names.join(", "))
    })
}

fn parse_orientation(value: &Value) -> Result<Orientation, String> {
    match to_text(value, "direction")?.to_ascii_lowercase().as_str() {
        "vertical" | "column" => Ok(Orientation::Vertical),
        "horizontal" | "row" => Ok(Orientation::Horizontal),
        other => Err(format!(
            "orientation must be vertical or horizontal (got '{other}')"
        )),
    }
}

fn parse_fit(value: &Value) -> Result<UiFit, String> {
    match to_text(value, "fit")?.to_ascii_lowercase().as_str() {
        "contain" => Ok(UiFit::Contain),
        "stretch" => Ok(UiFit::Stretch),
        other => Err(format!("fit must be contain or stretch (got '{other}')")),
    }
}

/// A column given as a title, or as `{ id, title, width }`.
fn parse_column(value: &Value, index: usize) -> Result<Column, String> {
    const DEFAULT_WIDTH: f32 = 120.0;
    match value {
        Value::Object(obj) => {
            let props = Some(obj.as_slice());
            let title = prop_text(props, "title")?.unwrap_or_default();
            let id = prop_text(props, "id")?.unwrap_or_else(|| title.clone());
            let width = prop_f32(props, "width")?.unwrap_or(DEFAULT_WIDTH);
            let mut column = Column::new(id, title, width);
            if let Some(resizable) = prop_value(props, "resizable") {
                column = column.with_resizable(to_bool(resizable, "resizable")?);
            }
            if let Some(sortable) = prop_value(props, "sortable") {
                column = column.with_sortable(to_bool(sortable, "sortable")?);
            }
            Ok(column)
        }
        other => {
            let title = to_text(other, "columns")?;
            Ok(Column::new(format!("column{index}"), title, DEFAULT_WIDTH))
        }
    }
}

fn snap_to_step(value: f32, min: f32, max: f32, step: f32) -> f32 {
    if step > 0.0 && max > min {
        let steps = ((value - min) / step).round();
        (min + steps * step).clamp(min, max)
    } else {
        value.clamp(min, max)
    }
}

// ---- reading what a script wrote ----------------------------------------------------------------------------------

fn parse_props<'a>(name: &str, args: &'a [Value]) -> Result<Props<'a>, String> {
    match args {
        [] => Ok(None),
        [Value::Object(obj)] => Ok(Some(obj.as_slice())),
        [Value::Null] => Ok(None),
        [_] => Err(format!(
            "{name} expects nothing, or one object with properties to set."
        )),
        _ => Err(format!("{name} expects at most one object argument.")),
    }
}

/// Fails on a property the widget has no use for, as C# does ("has no property called").
/// `common` says whether the properties every component has are allowed too.
fn check_props(
    widget: &str,
    props: Props<'_>,
    accepted: &[&str],
    common: bool,
) -> Result<(), String> {
    property_help::note(accepted, common);
    let Some(obj) = props else {
        return Ok(());
    };
    for (key, _) in obj {
        let key = key.as_str();
        if accepted.contains(&key)
            || (common && (COMMON_KEYS.contains(&key) || key.starts_with("on_")))
        {
            continue;
        }
        if common && Visual::handles(key) {
            continue;
        }
        return Err(format!("{widget} has no property called '{key}'."));
    }
    Ok(())
}

fn prop_value<'a>(props: Props<'a>, key: &str) -> Option<&'a Value> {
    props.and_then(|obj| obj.iter().find_map(|(k, v)| (k == key).then_some(v)))
}

fn prop_text(props: Props<'_>, key: &str) -> Result<Option<String>, String> {
    prop_value(props, key).map(|v| to_text(v, key)).transpose()
}

fn prop_f32(props: Props<'_>, key: &str) -> Result<Option<f32>, String> {
    prop_value(props, key).map(|v| to_f32(v, key)).transpose()
}

fn prop_array<'a>(props: Props<'a>, key: &str) -> Option<&'a [Value]> {
    match prop_value(props, key) {
        Some(Value::Array(items)) => Some(items.as_slice()),
        _ => None,
    }
}

fn prop_texts(props: Props<'_>, key: &str) -> Result<Option<Vec<String>>, String> {
    match prop_value(props, key) {
        None => Ok(None),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| to_text(item, key))
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(format!("{key} must be a list of texts")),
    }
}

fn to_text(value: &Value, what: &str) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(format_number(*n)),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(format!("{what} must be a string")),
    }
}

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

fn to_bool(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(b) => Ok(*b),
        _ => Err(format!("{what} must be true or false")),
    }
}

fn to_f32(value: &Value, what: &str) -> Result<f32, String> {
    match value {
        Value::Number(n) => Ok(*n as f32),
        _ => Err(format!("{what} must be a number")),
    }
}

fn to_vec2(value: &Value, what: &str) -> Result<Vec2, String> {
    match value {
        Value::Vector(values) => match values.as_slice() {
            [x, y] | [x, y, _] | [x, y, _, _] => Ok(Vec2::new(*x, *y)),
            _ => Err(format!("{what} must be a vec(x, y) or number")),
        },
        Value::Array(values) => match values.as_slice() {
            [x, y, ..] => Ok(Vec2::new(to_f32(x, what)?, to_f32(y, what)?)),
            _ => Err(format!("{what} must be a vec(x, y) or number")),
        },
        Value::Number(n) => Ok(Vec2::splat(*n as f32)),
        _ => Err(format!("{what} must be a vec(x, y) or number")),
    }
}

fn to_insets(value: &Value, what: &str) -> Result<Insets, String> {
    const SHAPE: &str =
        "must be a number, vec(horizontal, vertical) or vec(left, top, right, bottom)";
    match value {
        Value::Number(n) => Ok(Insets::all(*n as f32)),
        Value::Vector(values) => match values.as_slice() {
            [all] => Ok(Insets::all(*all)),
            [horizontal, vertical] => Ok(Insets::symmetric(*horizontal, *vertical)),
            [left, top, right, bottom] => Ok(Insets::new(*left, *top, *right, *bottom)),
            _ => Err(format!("{what} {SHAPE}")),
        },
        Value::Array(values) => match values.as_slice() {
            [all] => Ok(Insets::all(to_f32(all, what)?)),
            [horizontal, vertical] => Ok(Insets::symmetric(
                to_f32(horizontal, what)?,
                to_f32(vertical, what)?,
            )),
            [left, top, right, bottom] => Ok(Insets::new(
                to_f32(left, what)?,
                to_f32(top, what)?,
                to_f32(right, what)?,
                to_f32(bottom, what)?,
            )),
            _ => Err(format!("{what} {SHAPE}")),
        },
        _ => Err(format!("{what} {SHAPE}")),
    }
}

fn to_color(value: &Value, what: &str) -> Result<Color, String> {
    const SHAPE: &str = "must be a vec(r,g,b) or vec(r,g,b,a)";
    match value {
        Value::Vector(values) => match values.as_slice() {
            [r, g, b] => Ok(Color::rgba(*r, *g, *b, 1.0)),
            [r, g, b, a] => Ok(Color::rgba(*r, *g, *b, *a)),
            _ => Err(format!("{what} {SHAPE}")),
        },
        Value::Array(values) => match values.as_slice() {
            [r, g, b] => Ok(Color::rgba(
                to_f32(r, what)?,
                to_f32(g, what)?,
                to_f32(b, what)?,
                1.0,
            )),
            [r, g, b, a] => Ok(Color::rgba(
                to_f32(r, what)?,
                to_f32(g, what)?,
                to_f32(b, what)?,
                to_f32(a, what)?,
            )),
            _ => Err(format!("{what} {SHAPE}")),
        },
        _ => Err(format!("{what} {SHAPE}")),
    }
}

fn parse_fill(value: &Value) -> Result<Fill, String> {
    match to_text(value, "fill")?.to_ascii_lowercase().as_str() {
        "none" => Ok(Fill::None),
        "horizontal" => Ok(Fill::Horizontal),
        "vertical" => Ok(Fill::Vertical),
        "both" => Ok(Fill::Both),
        other => Err(format!(
            "fill must be one of: none, horizontal, vertical, both (got '{other}')"
        )),
    }
}

fn parse_direction(value: &Value) -> Result<Direction, String> {
    match to_text(value, "direction")?.to_ascii_lowercase().as_str() {
        "vertical" => Ok(Direction::Vertical),
        "horizontal" => Ok(Direction::Horizontal),
        other => Err(format!(
            "direction must be one of: vertical, horizontal (got '{other}')"
        )),
    }
}

fn parse_origin(value: &Value, what: &str) -> Result<Origin, String> {
    let text = to_text(value, what)?;
    match text.to_ascii_lowercase().replace('-', "_").as_str() {
        "top_left" => Ok(Origin::TopLeft),
        "top" => Ok(Origin::Top),
        "top_right" => Ok(Origin::TopRight),
        "left" => Ok(Origin::Left),
        "center" => Ok(Origin::Center),
        "right" => Ok(Origin::Right),
        "bottom_left" => Ok(Origin::BottomLeft),
        "bottom" => Ok(Origin::Bottom),
        "bottom_right" => Ok(Origin::BottomRight),
        _ => Err(format!(
            "{what} must be an origin name like top_left, center, bottom_right (got '{text}')"
        )),
    }
}

fn control_mut<T: crate::Widget>(ui: &mut Ui, id: WidgetId) -> Result<&mut T, String> {
    if ui.get::<T>(id).is_some() {
        return ui.get_mut::<T>(id).ok_or_else(|| "Missing widget".into());
    }
    if ui.get::<Styled<T>>(id).is_some() {
        return Ok(&mut ui.get_mut::<Styled<T>>(id).unwrap().inner);
    }
    if ui.get::<SkinnedSurface<T>>(id).is_none() {
        return Err(format!("Expected {}", std::any::type_name::<T>()));
    }
    ui.get_mut::<SkinnedSurface<T>>(id)
        .map(|s| &mut s.inner)
        .ok_or_else(|| format!("Expected {}", std::any::type_name::<T>()))
}

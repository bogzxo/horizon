//! Looking into a running 2D game: the scene tree, the inspector and the editor bridge
//! (`Horizon.UI/Engine/Debugging`: `Inspectable`, `SceneTreeView`, `InspectorView`, and the
//! `Horizon.Engine.Bridge` agent that lets Hex do the same from outside).
//!
//! Rust has no reflection, so what the C# `Inspectable.MembersOf` finds by looking at a
//! type, a Rust type says about itself with an [`InspectType`]: its fields, how each is read
//! and written, the range of a slider, which three numbers are a colour. A type is described
//! once and registered for the inspector with [`Inspect2D::register_component`]. An
//! `Entity` and its `Transform2D` are described already.
//!
//! The parts, each usable on its own:
//!
//! - [`value`]: what a row holds ([`Value`], [`ValueKind`]) and which Rust types can be a row
//!   ([`InspectValue`], every number, `bool`, `String`, the `glam` vectors, `Color`, `Option`).
//! - [`descriptor`]: [`InspectType`], the members of a type and the way into what is inside.
//! - [`inspector`]: [`Inspector`], what can be selected ([`Target`]) and the registry of
//!   described component types, with the numbers the bridge protocol names things by.
//! - [`scene_tree`]: [`SceneTree`], the world as the `TreeView` of `horizon_ui`.
//! - [`panel`]: [`InspectorPanel`], the selected thing as a `FormPanel`, edited in place.
//! - `bridge` (feature `tools`): [`EngineBridge2D`], the opt-in connection to an editor.
//!
//! [`Inspect2D`] puts a tree widget and a form widget in a [`Ui`](horizon_ui::Ui) and keeps
//! them going: call [`attach`](Inspect2D::attach) once, [`update`](Inspect2D::update) every
//! frame, and give it the actions the UI drains ([`handle_action`](Inspect2D::handle_action)).
//!
//! What differs from C#, and why:
//!
//! - `horizon_scene` stores a component as `dyn Component` and returns it only as a type
//!   that is asked for. The inspector therefore knows a component by the types registered
//!   with it; one that was not registered is listed in the tree and can be looked at, but
//!   has no rows. Whether a component is switched on can be set but not read back, so the
//!   bridge always says a component is on.
//! - A member that holds a struct is edited through a path of borrows
//!   (`Entity.Transform.Position`), so nothing is copied out and put back
//!   (`WriteBackStructs` is not needed).
//! - `FormPanel` has no colour picker and keeps its numbers as `f32`, so a colour is four
//!   boxes from 0 to 1 and a whole number over 16 777 216 is shown rounded, the bridge keeps
//!   all of its digits.
//! - What the C# debugger does with a camera, a gizmo, picking, prefabs and scene files
//!   belongs to the editor and is not part of this module.

pub mod descriptor;
pub mod inspector;
pub mod panel;
pub mod scene_tree;
pub mod value;

#[cfg(feature = "tools")]
pub mod bridge;

use horizon_scene::{Component, World};
use horizon_ui::forms::FormPanel;
use horizon_ui::tree_widget::TreeWidget;
use horizon_ui::{Action, Ui, WidgetId};

pub use descriptor::{InspectType, MemberInfo, MemberSnapshot, Snapshot};
pub use inspector::{Description, Inspector, Target, TargetKind};
pub use panel::{InspectorPanel, Status};
pub use scene_tree::SceneTree;
pub use value::{Hint, InspectValue, Number, NumberKind, Value, ValueKind};

#[cfg(feature = "tools")]
pub use bridge::{Activity, EngineBridge2D, reload_failed, reloaded};

/// The scene tree and the inspector of a 2D game, as two widgets of its UI.
pub struct Inspect2D {
    inspector: Inspector,
    tree: SceneTree,
    panel: InspectorPanel,
    tree_widget: Option<WidgetId>,
    form_widget: Option<WidgetId>,
    scene_name: String,
}

impl Default for Inspect2D {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspect2D {
    pub fn new() -> Self {
        Self {
            inspector: Inspector::new(),
            tree: SceneTree::new(),
            panel: InspectorPanel::new(),
            tree_widget: None,
            form_widget: None,
            scene_name: String::new(),
        }
    }

    /// Registers what a component of type `T` shows in the inspector.
    pub fn register_component<T: Component>(&mut self, ty: InspectType<T>) {
        self.inspector.register(ty);
    }

    pub fn inspector(&self) -> &Inspector {
        &self.inspector
    }

    /// The registry, for the bridge to name things by.
    pub fn inspector_mut(&mut self) -> &mut Inspector {
        &mut self.inspector
    }

    pub fn panel(&self) -> &InspectorPanel {
        &self.panel
    }

    pub fn tree(&self) -> &SceneTree {
        &self.tree
    }

    /// What the world at the top of the tree is called.
    pub fn set_scene_name(&mut self, name: impl Into<String>) {
        self.scene_name = name.into();
    }

    pub fn scene_name(&self) -> &str {
        &self.scene_name
    }

    /// Adds the tree and the form to `ui` and returns their widgets, so the game can lay
    /// them out. They stay empty until [`update`](Self::update) is called.
    pub fn attach(&mut self, ui: &mut Ui) -> (WidgetId, WidgetId) {
        let tree = ui.add(TreeWidget::new(horizon_ui::tree::TreeView::new()));
        let form = ui.add(FormPanel::new());
        self.tree_widget = Some(tree);
        self.form_widget = Some(form);
        (tree, form)
    }

    /// Takes a tree widget and a form panel the game already has, for a layout of its own.
    pub fn attach_to(&mut self, tree: WidgetId, form: WidgetId) {
        self.tree_widget = Some(tree);
        self.form_widget = Some(form);
    }

    pub fn tree_widget(&self) -> Option<WidgetId> {
        self.tree_widget
    }

    pub fn form_widget(&self) -> Option<WidgetId> {
        self.form_widget
    }

    /// What is selected.
    pub fn selected(&self) -> Option<Target> {
        self.panel.target()
    }

    /// Reads the world into the tree, and what is selected into the form, as often as they
    /// need. Call it every frame with the seconds that passed.
    pub fn update(&mut self, ui: &mut Ui, world: &World, dt: f32) {
        let Self {
            inspector,
            tree,
            panel,
            tree_widget,
            form_widget,
            scene_name,
        } = self;
        if let Some(widget) = tree_widget.and_then(|id| ui.get_mut::<TreeWidget>(id)) {
            // The tree lives in the widget, the walker works on it while it has it
            std::mem::swap(tree.view_mut(), widget.tree_mut());
            tree.update(dt, world, inspector, scene_name);
            std::mem::swap(tree.view_mut(), widget.tree_mut());
        }
        if let Some(form) = form_widget.and_then(|id| ui.get_mut::<FormPanel>(id)) {
            panel.update(form, dt, world, inspector, scene_name);
        }
    }

    /// Selects something from outside of the tree, the bridge or a click in the game.
    pub fn select(&mut self, ui: &mut Ui, target: Option<Target>) {
        if let Some(widget) = self.tree_widget.and_then(|id| ui.get_mut::<TreeWidget>(id)) {
            std::mem::swap(self.tree.view_mut(), widget.tree_mut());
            self.tree.select(target);
            std::mem::swap(self.tree.view_mut(), widget.tree_mut());
        }
        self.panel.show(target);
    }

    /// What to do with an action the UI emitted. Returns whether it was the inspector's,
    /// a selection in the tree or a change in the form.
    pub fn handle_action(
        &mut self,
        ui: &mut Ui,
        widget: WidgetId,
        action: &Action,
        world: &mut World,
    ) -> bool {
        let Action::Custom(name) = action else {
            return false;
        };
        if Some(widget) == self.tree_widget && name.starts_with("tree.select:") {
            let selected = match ui.get_mut::<TreeWidget>(widget) {
                Some(w) => {
                    std::mem::swap(self.tree.view_mut(), w.tree_mut());
                    let selected = self.tree.selected();
                    std::mem::swap(self.tree.view_mut(), w.tree_mut());
                    selected
                }
                None => return false,
            };
            self.panel.show(selected);
            return true;
        }
        if Some(widget) == self.form_widget {
            if let Some(key) = name.strip_prefix("changed:") {
                let Some(form) = ui.get_mut::<FormPanel>(widget) else {
                    return false;
                };
                return self.panel.changed(form, key, world, &self.inspector);
            }
            // A box that was emptied holds nothing to write, the field keeps what it had
            return name.starts_with("cleared:");
        }
        false
    }

    /// Follows what a bridge frame did: what the tool selected, and that the scene was
    /// written to.
    #[cfg(feature = "tools")]
    pub fn follow(&mut self, ui: &mut Ui, activity: &Activity) {
        if let Some(target) = activity.selected {
            self.select(ui, Some(target));
        }
        if activity.wrote {
            self.panel.invalidate();
        }
    }
}

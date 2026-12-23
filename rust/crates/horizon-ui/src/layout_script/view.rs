//! A [`LayoutTree`] as widgets, and kept as the tree is from one moment to the next.

use std::collections::HashMap;
use std::rc::Rc;

use super::document::{LayoutTree, TreePart};
use super::*;

/// The widgets of a layout. What changes in the tree is changed in them, and only another set of parts makes them anew,
/// so what moves goes on moving.
pub struct LayoutView {
    tree: LayoutTree,
    scope: u64,
    widgets: Vec<WidgetId>,
    handles: HashMap<String, Value>,
    /// Which part each name is.
    names: Vec<(String, WidgetId)>,
    assets: Option<Rc<dyn AssetResolver>>,
}

impl LayoutView {
    /// Makes the widgets of a layout. `assets` reads the files its images name.
    pub fn build(ui: &mut Ui, tree: LayoutTree, assets: Option<Rc<dyn AssetResolver>>) -> Result<Self, String> {
        let mut view = Self { tree, scope: 0, widgets: vec![], handles: HashMap::new(), names: vec![], assets };
        view.make(ui)?;
        Ok(view)
    }

    pub fn tree(&self) -> &LayoutTree {
        &self.tree
    }

    /// The parts that have a name.
    pub fn names(&self) -> &[(String, WidgetId)] {
        &self.names
    }

    pub fn get(&self, name: &str) -> Option<WidgetId> {
        self.names.iter().find(|(own, _)| own == name).map(|(_, id)| *id)
    }

    /// Shows the layout as it is now. A value nobody knows at the moment stays as it was.
    pub fn update(&mut self, ui: &mut Ui, mut tree: LayoutTree) -> Result<(), String> {
        keep_unknown(&mut tree.root, &self.tree.root);
        if tree.root == self.tree.root {
            self.tree = tree;
            return Ok(());
        }
        let mut changes = vec![];
        let same = differences(&self.tree.root, &tree.root, "", &mut changes);
        let set = same && self.set(ui, &changes).is_ok();
        self.tree = tree;
        if set {
            return Ok(());
        }
        self.remove(ui);
        self.make(ui)
    }

    /// Takes the widgets away again.
    pub fn remove(&mut self, ui: &mut Ui) {
        for id in self.widgets.drain(..).rev() {
            if ui.is_alive(id) {
                ui.remove(id);
            }
        }
        self.handles.clear();
        self.names.clear();
    }

    fn make(&mut self, ui: &mut Ui) -> Result<(), String> {
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.assets = self.assets.clone();
        let made = host.make_part(&self.tree.root, "", None, &mut self.handles, &mut self.names);
        if made.is_err() {
            host.rollback();
        }
        self.scope = host.scope;
        self.widgets = std::mem::take(&mut host.widgets);
        made
    }

    fn set(&mut self, ui: &mut Ui, changes: &[(String, &str, &Value)]) -> Result<(), String> {
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.scope = self.scope;
        host.assets = self.assets.clone();
        host.widgets = std::mem::take(&mut self.widgets);
        let mut set = || {
            for (path, name, value) in changes {
                let handle = self.handles.get(path).cloned().ok_or("no such part")?;
                host.property(&[handle, Value::String((*name).to_owned()), (*value).clone()])?;
            }
            Ok(())
        };
        let result = set();
        self.widgets = std::mem::take(&mut host.widgets);
        result
    }
}

impl LayoutHost<'_, '_, '_> {
    /// Makes the widgets of a part and of what is in it, for a layout that is loaded once.
    pub(super) fn make_tree(&mut self, tree: &LayoutTree) -> Result<Vec<(String, Value)>, String> {
        let (mut handles, mut names) = (HashMap::new(), vec![]);
        self.make_part(&tree.root, "", None, &mut handles, &mut names)?;
        let named = names.into_iter().filter_map(|(name, id)| {
            let handle = handles.values().find(|handle| self.resolve_widget(handle, &name) == Ok(id));
            handle.cloned().map(|handle| (name, handle))
        });
        Ok(named.collect())
    }

    fn make_part(
        &mut self,
        part: &TreePart,
        above: &str,
        parent: Option<&Value>,
        handles: &mut HashMap<String, Value>,
        names: &mut Vec<(String, WidgetId)>,
    ) -> Result<(), String> {
        let mut properties = part.properties.clone();
        properties.extend(parent.map(|parent| ("parent".to_owned(), parent.clone())));
        let at = |error: String| {
            let error = error.replace("compositor.", "");
            format!("{}: {error}", part.line)
        };
        let handle = self.call(&format!("compositor.{}", part.kind), &[Value::Object(properties)]).map_err(at)?;
        if let Some(name) = &part.name {
            let id = self.resolve_widget(&handle, name).map_err(at)?;
            if self.ui.name(id).is_none() && self.ui.find(name).is_none() {
                self.ui.set_name(id, name);
            }
            names.push((name.clone(), id));
        }
        let path = format!("{above}/{}", part.key);
        for child in &part.children {
            self.make_part(child, &path, Some(&handle), handles, names)?;
        }
        handles.insert(path, handle);
        Ok(())
    }
}

/// Gives every value that isn't known now the one it had.
fn keep_unknown(now: &mut TreePart, was: &TreePart) {
    for name in &now.unknown {
        if let Some(value) = was.property(name) {
            now.properties.push((name.clone(), value.clone()));
        }
    }
    for child in &mut now.children {
        if let Some(was) = was.children.iter().find(|was| was.key == child.key && was.kind == child.kind) {
            keep_unknown(child, was);
        }
    }
}

/// What has to be set to get from one part to the other. False if they have other parts or lack a property.
fn differences<'a>(
    was: &TreePart,
    now: &'a TreePart,
    above: &str,
    out: &mut Vec<(String, &'a str, &'a Value)>,
) -> bool {
    let fits = was.key == now.key
        && was.kind == now.kind
        && was.name == now.name
        && was.children.len() == now.children.len()
        && was.properties.iter().all(|(name, _)| now.property(name).is_some());
    if !fits {
        return false;
    }
    let path = format!("{above}/{}", now.key);
    for (name, value) in &now.properties {
        if was.property(name) != Some(value) {
            out.push((path.clone(), name, value));
        }
    }
    was.children.iter().zip(&now.children).all(|(was, now)| differences(was, now, &path, out))
}

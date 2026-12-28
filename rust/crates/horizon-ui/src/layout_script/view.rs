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
    places: Vec<((usize, usize), WidgetId)>,
    /// What the parts want done when somebody uses them.
    handlers: Vec<HandlerBinding>,
    assets: Option<Rc<dyn AssetResolver>>,
}

/// What somebody did with a part of a layout, by the name that its `on_*` property gives.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub name: String,
    /// What the part says now. Nothing for one that was only pressed.
    pub value: Option<Value>,
    /// The part hides what it says from whoever looks at the screen, so nobody may write it down either.
    pub is_secret: bool,
}

impl LayoutView {
    /// Makes the widgets of a layout. `assets` reads the files its images name.
    pub fn build(ui: &mut Ui, tree: LayoutTree, assets: Option<Rc<dyn AssetResolver>>) -> Result<Self, String> {
        let mut view =
            Self {
                tree,
                scope: 0,
                widgets: vec![],
                handles: HashMap::new(),
                names: vec![],
                places: vec![],
                handlers: vec![],
                assets,
            };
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

    /// Every part by the line and the column it is written at, those around others first.
    pub fn places(&self) -> &[((usize, usize), WidgetId)] {
        &self.places
    }

    pub fn get(&self, name: &str) -> Option<WidgetId> {
        self.names.iter().find(|(own, _)| own == name).map(|(_, id)| *id)
    }

    /// What an action of a widget means to the game: nothing if the layout doesn't say anything of it.
    pub fn said(&self, ui: &Ui, widget: WidgetId, action: &Action) -> Vec<Said> {
        let own = self.handlers.iter().filter(|handler| handler.widget == widget);
        let said = own.filter(|handler| scripted::is_meant(ui, widget, &handler.event, action));
        said.filter_map(|handler| {
            let HandlerRef::Name(name) = &handler.handler else { return None };
            let value = (handler.event != LayoutEvent::Pressed).then(|| scripted::changed_value(ui, widget));
            let is_secret = read::<TextBox>(ui, widget).is_some_and(TextBox::is_secret);
            Some(Said { name: name.clone(), value, is_secret })
        })
        .collect()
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
        self.places.clear();
        self.handlers.clear();
    }

    fn make(&mut self, ui: &mut Ui) -> Result<(), String> {
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.assets = self.assets.clone();
        let mut made_of = Made { handles: &mut self.handles, names: &mut self.names, places: &mut self.places };
        let made = host.make_part(&self.tree.root, "", None, &mut made_of);
        if made.is_err() {
            host.rollback();
        }
        self.scope = host.scope;
        self.widgets = std::mem::take(&mut host.widgets);
        self.handlers = std::mem::take(&mut host.handlers);
        made
    }

    fn set(&mut self, ui: &mut Ui, changes: &[(String, &str, &Value)]) -> Result<(), String> {
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.scope = self.scope;
        host.assets = self.assets.clone();
        host.widgets = std::mem::take(&mut self.widgets);
        host.handlers = std::mem::take(&mut self.handlers);
        let mut set = || {
            for (path, name, value) in changes {
                let handle = self.handles.get(path).cloned().ok_or("component not found")?;
                host.property(&[handle, Value::String((*name).to_owned()), (*value).clone()])?;
            }
            Ok(())
        };
        let result = set();
        self.widgets = std::mem::take(&mut host.widgets);
        self.handlers = std::mem::take(&mut host.handlers);
        result
    }
}

/// What came of the parts of a layout.
struct Made<'a> {
    handles: &'a mut HashMap<String, Value>,
    names: &'a mut Vec<(String, WidgetId)>,
    places: &'a mut Vec<((usize, usize), WidgetId)>,
}

impl LayoutHost<'_, '_, '_> {
    /// Makes the widgets of a part and of what is in it, for a layout that is loaded once.
    pub(super) fn make_tree(&mut self, tree: &LayoutTree) -> Result<Vec<(String, Value)>, String> {
        let (mut handles, mut names) = (HashMap::new(), vec![]);
        let mut made = Made { handles: &mut handles, names: &mut names, places: &mut vec![] };
        self.make_part(&tree.root, "", None, &mut made)?;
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
        made: &mut Made,
    ) -> Result<(), String> {
        let mut properties = part.properties.clone();
        properties.extend(parent.map(|parent| ("parent".to_owned(), parent.clone())));
        let at = |error: String| {
            let error = error.replace("compositor.", "");
            format!("{}: {error}", part.at.0)
        };
        let handle = self.call(&format!("compositor.{}", part.kind), &[Value::Object(properties)]).map_err(at)?;
        let id = self.resolve_widget(&handle, &part.kind).map_err(at)?;
        made.places.push((part.at, id));
        if let Some(name) = &part.name {
            if self.ui.name(id).is_none() && self.ui.find(name).is_none() {
                self.ui.set_name(id, name);
            }
            made.names.push((name.clone(), id));
        }
        let path = format!("{above}/{}", part.key);
        for child in &part.children {
            self.make_part(child, &path, Some(&handle), made)?;
        }
        made.handles.insert(path, handle);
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

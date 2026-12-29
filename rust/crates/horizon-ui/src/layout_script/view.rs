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
    /// Which one of its entries it says, for a part that has some.
    pub index: Option<usize>,
    /// The part hides what it says from whoever looks at the screen, so nobody may write it down either.
    pub is_secret: bool,
}

impl TreePart {
    /// The words that somebody sees on it.
    pub fn shown(&self) -> impl Iterator<Item = &str> {
        let words = ["text", "label", "title", "placeholder"].into_iter().filter_map(|name| match self.property(name) {
            Some(Value::String(words)) => Some(words.trim()),
            _ => None,
        });
        words.filter(|words| !words.is_empty())
    }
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

    /// All parts, those around others first.
    pub fn parts(&self) -> Vec<&TreePart> {
        fn add<'a>(part: &'a TreePart, all: &mut Vec<&'a TreePart>) {
            all.push(part);
            part.children.iter().for_each(|child| add(child, all));
        }
        let mut all = Vec::new();
        add(&self.tree.root, &mut all);
        all
    }

    /// The part with this name, or the first one that shows this text. `remove#2` is the second of those, for the lines of
    /// a list.
    pub fn find(&self, says: &str) -> Option<WidgetId> {
        let counted = || {
            let (says, number) = says.rsplit_once('#')?;
            self.meant(says).get(number.parse::<usize>().ok()?.checked_sub(1)?).copied()
        };
        self.meant(says).first().copied().or_else(counted)
    }

    /// The widgets with this name, or else those that show this text, in the order of the parts. Those around others come
    /// first.
    fn meant(&self, says: &str) -> Vec<WidgetId> {
        fn add<'a>(part: &'a TreePart, above: &str, all: &mut Vec<(&'a TreePart, String)>) {
            let path = format!("{above}/{}", part.key);
            let at = all.len();
            all.push((part, String::new()));
            part.children.iter().for_each(|child| add(child, &path, all));
            all[at].1 = path;
        }
        let mut all = Vec::new();
        add(&self.tree.root, "", &mut all);
        let of = |is_it: &dyn Fn(&TreePart) -> bool| -> Vec<WidgetId> {
            let parts = all.iter().filter(|(part, _)| is_it(part));
            parts.filter_map(|(_, path)| self.widgets.get(place_of(self.handles.get(path)?)?).copied()).collect()
        };
        let named = of(&|part| part.name.as_deref() == Some(says));
        if named.is_empty() { of(&|part| part.shown().any(|words| words.eq_ignore_ascii_case(says))) } else { named }
    }

    /// What an action of a widget means to the game: nothing if the layout doesn't say anything of it.
    pub fn said(&self, ui: &Ui, widget: WidgetId, action: &Action) -> Vec<Said> {
        let own = self.handlers.iter().filter(|handler| handler.widget == widget);
        let said = own.filter(|handler| scripted::is_meant(ui, widget, &handler.event, action));
        said.filter_map(|handler| {
            let HandlerRef::Name(name) = &handler.handler else { return None };
            let value = (handler.event != LayoutEvent::Pressed).then(|| scripted::changed_value(ui, widget));
            let is_secret = read::<TextBox>(ui, widget).is_some_and(TextBox::is_secret);
            let index = match action {
                Action::Selected(index) => Some(*index),
                _ => read::<Selector>(ui, widget).map(Selector::index),
            };
            Some(Said { name: name.clone(), value, index, is_secret })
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
        let fits = self.fit(ui, &tree.root);
        self.tree = tree;
        if fits == Ok(true) {
            return Ok(());
        }
        self.remove(ui);
        self.make(ui)
    }

    /// What somebody has just done to a part, which the widget shows already. So the next [`Self::update`] sets it only if the
    /// program has something else there. A property that the layout doesn't say stays the widget's own.
    pub fn note(&mut self, widget: WidgetId, property: &str, value: Value) {
        let Some((path, _)) = self.handles.iter().find(|(_, handle)| place_of(handle).and_then(|at| self.widgets.get(at)) == Some(&widget)) else {
            return;
        };
        if let Some(part) = at_path(&mut self.tree.root, path) {
            if let Some((_, old)) = part.properties.iter_mut().find(|(name, _)| name == property) {
                *old = value;
            }
        }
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

    /// Makes the widgets that are new, takes away those that are gone and changes the others, so whoever types into one of them goes
    /// on typing while the rest changes. False if the outermost one has to be made anew.
    fn fit(&mut self, ui: &mut Ui, now: &TreePart) -> Result<bool, String> {
        let mut host = LayoutHost::new(ui, None, BTreeSet::new(), 0);
        host.scope = self.scope;
        host.assets = self.assets.clone();
        host.widgets = std::mem::take(&mut self.widgets);
        host.handlers = std::mem::take(&mut self.handlers);
        let mut made = Made { handles: &mut self.handles, names: &mut self.names, places: &mut self.places };
        let result = host.fit_part(&self.tree.root, now, "", &mut made);
        self.widgets = std::mem::take(&mut host.widgets);
        self.handlers = std::mem::take(&mut host.handlers);
        self.tidy(ui);
        result
    }

    /// Forgets the widgets that are gone.
    fn tidy(&mut self, ui: &Ui) {
        let alive = self.widgets.iter().filter(|&&id| ui.is_alive(id)).count();
        if alive == self.widgets.len() {
            return;
        }
        self.names.retain(|&(_, id)| ui.is_alive(id));
        self.places.retain(|&(_, id)| ui.is_alive(id));
        self.handlers.retain(|handler| ui.is_alive(handler.widget));
        let widgets = &self.widgets;
        self.handles.retain(|_, handle| place_of(handle).and_then(|at| widgets.get(at)).is_some_and(|&id| ui.is_alive(id)));
        // The handles are places in the list, so it only gets shorter once in a while.
        if self.widgets.len() < 2 * alive + 64 {
            return;
        }
        let mut places = Vec::with_capacity(self.widgets.len());
        let mut kept = Vec::with_capacity(alive);
        for &id in &self.widgets {
            places.push(kept.len());
            if ui.is_alive(id) {
                kept.push(id);
            }
        }
        for handle in self.handles.values_mut() {
            if let Some(at) = place_of(handle) {
                *handle = widget_handle(self.scope, places[at]);
            }
        }
        self.widgets = kept;
    }
}

/// Which one of the widgets a handle is.
fn place_of(handle: &Value) -> Option<usize> {
    handle.get(horizon_hidl::HANDLE_KEY).and_then(Value::as_str)?.split_once(':')?.1.parse().ok()
}

/// The part with this path, which is made of the keys of those around it.
fn at_path<'a>(root: &'a mut TreePart, path: &str) -> Option<&'a mut TreePart> {
    let rest = path.strip_prefix('/')?.strip_prefix(root.key.as_str())?;
    if rest.is_empty() {
        return Some(root);
    }
    root.children.iter_mut().find_map(|child| at_path(child, rest))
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

    /// Changes the widget of a part into what the part is now. False if it has to be made anew.
    fn fit_part(&mut self, was: &TreePart, now: &TreePart, above: &str, made: &mut Made) -> Result<bool, String> {
        let is_same_kind = was.key == now.key && was.kind == now.kind && was.name == now.name;
        // Nobody knows what a property was before a layout set it.
        if !is_same_kind || was.properties.iter().any(|(name, _)| now.property(name).is_none()) {
            return Ok(false);
        }
        let has_others = was.children.len() != now.children.len() || was.children.iter().zip(&now.children).any(|(was, now)| was.key != now.key);
        if has_others && !HOLDERS.contains(&now.kind.as_str()) {
            return Ok(false);
        }
        let path = format!("{above}/{}", now.key);
        let handle = made.handles.get(&path).cloned().ok_or("component not found")?;
        for (name, value) in &now.properties {
            if was.property(name) != Some(value) && self.property(&[handle.clone(), Value::String(name.clone()), value.clone()]).is_err() {
                return Ok(false);
            }
        }
        let mut before: HashMap<&str, &TreePart> = was.children.iter().map(|child| (child.key.as_str(), child)).collect();
        if has_others {
            let stays: BTreeSet<&str> = now.children.iter().map(|child| child.key.as_str()).collect();
            for gone in was.children.iter().filter(|child| !stays.contains(child.key.as_str())) {
                self.take_away(gone, &path, made);
            }
        }
        let mut is_new = has_others;
        for child in &now.children {
            let old = before.remove(child.key.as_str());
            if let Some(old) = old {
                if old == child || self.fit_part(old, child, &path, made)? {
                    continue;
                }
                self.take_away(old, &path, made);
            }
            self.make_part(child, &path, Some(&handle), made)?;
            is_new = true;
        }
        if is_new {
            let id = self.resolve_widget(&handle, &now.kind)?;
            let widget = |child: &TreePart| {
                let handle = made.handles.get(&format!("{path}/{}", child.key))?;
                self.resolve_widget(handle, &child.kind).ok().filter(|&widget| self.ui.parent(widget) == Some(id))
            };
            let order: Vec<_> = now.children.iter().filter_map(widget).collect();
            self.ui.order_children(id, &order);
        }
        Ok(true)
    }

    fn take_away(&mut self, part: &TreePart, above: &str, made: &Made) {
        let handle = made.handles.get(&format!("{above}/{}", part.key));
        if let Some(id) = handle.and_then(|handle| self.resolve_widget(handle, &part.kind).ok()) {
            self.ui.remove(id);
        }
    }
}

/// The parts whose children stand in them as they are. Others make something of them, such as the pages of `tabs`.
const HOLDERS: [&str; 7] = ["stack", "grid", "scroll", "panel", "group", "button", "window"];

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

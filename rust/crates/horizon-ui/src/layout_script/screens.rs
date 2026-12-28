//! Everything a program's scripts put on screen out of their layouts, kept together: the C# `UIScriptedScreens`.
//!
//! The views of a file (one of each kind for every file, made the first time it is shown and kept until the file goes),
//! the pages of a tab panel and the little windows over everything. They are ticked here, closed here when their owner
//! is read again or a file goes, and what goes wrong in them is said through the two callbacks it is made with.
//! `F` is whatever a view is of (Hex's documents).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use glam::Vec2;
use horizon_layout::{Fill, Style};

use super::IncludeResolver;
use super::scripted::{HostKinds, LayoutOptions, ScriptedLayout, SharedOwner};
use crate::dialogs::{Dialog, DialogChoice};
use crate::panels::{Panel, TabPanel, WindowPanel, window_action};
use crate::skin::{AssetResolver, Skin};
use crate::widget::Action;
use crate::{Ui, WidgetId};

/// A layout to make: its text, where it came from, and what it is read with.
pub struct LayoutSource<'a> {
    pub text: &'a str,
    pub path: &'a str,
    /// Reads the files the layout includes.
    pub resolver: Option<&'a mut IncludeResolver<'a>>,
    pub skin: Option<&'a Skin>,
    /// Reads the files `compositor.image({ file })` names.
    pub assets: Option<Rc<dyn AssetResolver>>,
}

impl<'a> LayoutSource<'a> {
    pub fn new(text: &'a str, path: &'a str) -> Self {
        Self {
            text,
            path,
            resolver: None,
            skin: None,
            assets: None,
        }
    }
}

/// A layout that is the body of a dialog: the dialog, the holder the layout is in, and the layout.
struct DialogView {
    layout: ScriptedLayout,
    dialog: WidgetId,
    holder: WidgetId,
}

struct Page {
    layout: ScriptedLayout,
    title: String,
    changed: Box<dyn FnMut()>,
}

pub struct ScriptedScreens<F> {
    views: HashMap<(F, String), ScriptedLayout>,
    pages: Vec<Page>,
    windows: Vec<ScriptedLayout>,
    dialogs: Vec<DialogView>,
    problem: Box<dyn FnMut(String)>,
    failed: Box<dyn FnMut(&str)>,
    /// The owners that were reported, so each is said to have failed the once.
    reported: HashSet<usize>,
    /// The kinds of component the host makes known to every layout made here.
    kinds: Option<HostKinds>,
}

fn fill_both() -> Style {
    Style {
        fill: Fill::Both,
        ..Style::default()
    }
}

fn owner_key(owner: &SharedOwner) -> usize {
    Rc::as_ptr(owner).cast::<()>() as usize
}

impl<F: Eq + Hash + Clone> ScriptedScreens<F> {
    /// `problem` is told of a layout that does not build or one that fails, `failed` of an owner that did, by name.
    pub fn new(problem: impl FnMut(String) + 'static, failed: impl FnMut(&str) + 'static) -> Self {
        Self {
            views: HashMap::new(),
            pages: Vec::new(),
            windows: Vec::new(),
            dialogs: Vec::new(),
            problem: Box::new(problem),
            failed: Box::new(failed),
            reported: HashSet::new(),
            kinds: None,
        }
    }

    /// Makes the kinds of component of the host known to every layout made from now on (`compositor.terminal_panel`).
    pub fn with_kinds(mut self, kinds: HostKinds) -> Self {
        self.kinds = Some(kinds);
        self
    }

    /// The kinds the host made known.
    pub fn kinds(&self) -> Option<&HostKinds> {
        self.kinds.as_ref()
    }

    /// Whether there is anything at all, nothing ticks while there isn't.
    pub fn any(&self) -> bool {
        !self.views.is_empty()
            || !self.pages.is_empty()
            || !self.windows.is_empty()
            || !self.dialogs.is_empty()
    }

    /// The views made so far, of every file.
    pub fn views(&self) -> impl Iterator<Item = &ScriptedLayout> {
        self.views.values()
    }

    /// The pages made, in the order they were.
    pub fn pages(&self) -> impl Iterator<Item = &ScriptedLayout> {
        self.pages.iter().map(|page| &page.layout)
    }

    /// The windows that are up.
    pub fn windows(&self) -> &[ScriptedLayout] {
        &self.windows
    }

    /// What a page says on its tab.
    pub fn title_of(&self, page: &ScriptedLayout) -> &str {
        self.pages
            .iter()
            .find(|candidate| candidate.layout.root() == page.root())
            .map_or("", |candidate| candidate.title.as_str())
    }

    /// The view of a kind made for a file, `None` when there isn't one yet.
    pub fn view(&self, of: &F, id: &str) -> Option<&ScriptedLayout> {
        self.views.get(&(of.clone(), id.to_owned()))
    }

    pub fn view_mut(&mut self, of: &F, id: &str) -> Option<&mut ScriptedLayout> {
        self.views.get_mut(&(of.clone(), id.to_owned()))
    }

    /// A layout of a script made inside of something, its handlers the owner's to call. `None`, said, if it doesn't
    /// build. Nothing keeps it, it is for what has a place of its own (a page of the settings).
    pub fn make(
        &mut self,
        ui: &mut Ui,
        owner: &SharedOwner,
        kind: &str,
        source: LayoutSource<'_>,
        into: WidgetId,
        file: Option<&str>,
        close: Option<Box<dyn FnMut(&mut Ui)>>,
        room: Option<Box<dyn Fn(&Ui) -> Vec2>>,
    ) -> Option<ScriptedLayout> {
        let options = LayoutOptions {
            resolver: source.resolver,
            skin: source.skin,
            assets: source.assets,
            parent: Some(into),
            owner: Some(Rc::clone(owner)),
            kind: kind.to_owned(),
            close,
            room,
            kinds: self.kinds.clone(),
        };
        match ScriptedLayout::load(ui, source.text, file.unwrap_or(source.path), options) {
            Ok(layout) => Some(layout),
            Err(message) => {
                let name = owner.borrow().name().to_owned();
                (self.problem)(format!("{name}: can't build {}: {message}", source.path));
                None
            }
        }
    }

    /// A view of a kind made for a file, in a holder of its own inside `views`, which is the room it has. `None`,
    /// said, when its layout doesn't build.
    pub fn make_view(
        &mut self,
        ui: &mut Ui,
        owner: &SharedOwner,
        id: &str,
        of: F,
        source: LayoutSource<'_>,
        views: WidgetId,
        file: Option<&str>,
    ) -> Option<&mut ScriptedLayout> {
        let holder = ui.add_child(views, Panel::new());
        ui.set_style(holder, fill_both());
        // What it has room for is the panel the views go in, the holder is only as big as what is in it.
        let room: Box<dyn Fn(&Ui) -> Vec2> = Box::new(move |ui| {
            ui.bounds(views)
                .map_or(Vec2::ZERO, |bounds| Vec2::new(bounds.width, bounds.height))
        });
        let Some(made) = self.make(ui, owner, "view", source, holder, file, None, Some(room))
        else {
            ui.remove(holder);
            return None;
        };
        let key = (of, id.to_owned());
        self.views.insert(key.clone(), made);
        self.views.get_mut(&key)
    }

    /// A page of a tab panel out of a layout, its tab saying `title`. `changed` once the pages are different, it was
    /// made or it closed itself.
    pub fn make_page(
        &mut self,
        ui: &mut Ui,
        owner: &SharedOwner,
        title: &str,
        source: LayoutSource<'_>,
        tabs: WidgetId,
        mut changed: Box<dyn FnMut()>,
    ) -> Option<&ScriptedLayout> {
        let Some(panel) = ui.get_mut::<TabPanel>(tabs) else {
            (self.problem)(format!(
                "{}: a page requires a tab panel as its parent.",
                owner.borrow().name()
            ));
            return None;
        };
        panel.add_tab(title);
        let page = ui.add_child(tabs, Panel::new());
        ui.set_style(page, fill_both());

        // Closing a page takes its panel and its tab away.
        let close: Box<dyn FnMut(&mut Ui)> = Box::new(move |ui| {
            let index = ui
                .children(tabs)
                .and_then(|children| children.iter().position(|child| *child == page));
            ui.remove(page);
            if let (Some(index), Some(panel)) = (index, ui.get_mut::<TabPanel>(tabs)) {
                let mut titles = panel.tabs().to_vec();
                if index < titles.len() {
                    titles.remove(index);
                    panel.set_tabs(titles);
                }
            }
        });
        let Some(made) = self.make(
            ui,
            owner,
            "panel page",
            source,
            page,
            None,
            Some(close),
            None,
        ) else {
            // The page and its tab, which nothing made use of.
            let index = ui
                .children(tabs)
                .and_then(|children| children.iter().position(|child| *child == page));
            ui.remove(page);
            if let (Some(index), Some(panel)) = (index, ui.get_mut::<TabPanel>(tabs)) {
                let mut titles = panel.tabs().to_vec();
                if index < titles.len() {
                    titles.remove(index);
                    panel.set_tabs(titles);
                }
            }
            return None;
        };
        changed();
        self.pages.push(Page {
            layout: made,
            title: title.to_owned(),
            changed,
        });
        self.pages.last().map(|page| &page.layout)
    }

    /// A little window over everything out of a layout, dragged by its title, bigger by its corner and gone with its
    /// x, kept while it is up.
    pub fn make_window(
        &mut self,
        ui: &mut Ui,
        owner: &SharedOwner,
        title: &str,
        source: LayoutSource<'_>,
        size: Vec2,
    ) -> Option<&ScriptedLayout> {
        let window = ui.add(
            WindowPanel::new(title)
                .with_closable(true)
                .with_resize_grip(true),
        );
        let mut style = Style::default();
        style.size = size;
        style.padding = horizon_core::Insets::all(8.0);
        ui.set_style(window, style);
        let close: Box<dyn FnMut(&mut Ui)> = Box::new(move |ui| {
            ui.remove(window);
        });
        let Some(made) = self.make(ui, owner, "window", source, window, None, Some(close), None)
        else {
            ui.remove(window);
            return None;
        };
        self.windows.push(made);
        self.windows.last()
    }

    /// A dialog (`heading`, `message` and its `choices`, modal) whose body is a layout of `body` in size, the card
    /// growing to hold it. The layout's widgets are children of a holder inside the dialog, put where the dialog says
    /// its body is by [`place_dialogs`](Self::place_dialogs), which the program calls with its font once a frame. The
    /// dialog is closed by its choices, the layout's `ui.close()` or the owner being read again, and is taken off the
    /// screen (and let go of by the modal focus) when it says `dialog.closed`. `None`, said, if the layout fails.
    #[allow(clippy::too_many_arguments)]
    pub fn make_dialog(
        &mut self,
        ui: &mut Ui,
        owner: &SharedOwner,
        heading: &str,
        message: &str,
        choices: Vec<DialogChoice>,
        source: LayoutSource<'_>,
        body: Vec2,
    ) -> Option<WidgetId> {
        let mut dialog = Dialog::new(heading, message, choices).with_body_size(body);
        dialog.set_body_tab_stops(true);
        let dialog = ui.add(dialog);
        let holder = ui.add_child(dialog, Panel::new());
        let mut style = fill_both();
        style.anchor = horizon_core::Origin::TopLeft;
        style.size = body;
        ui.set_style(holder, style);
        let room: Box<dyn Fn(&Ui) -> Vec2> = Box::new(move |_| body);
        let Some(made) = self.make(ui, owner, "dialog", source, holder, None, None, Some(room))
        else {
            ui.remove(dialog);
            return None;
        };
        ui.set_modal(dialog, true);
        self.dialogs.push(DialogView {
            layout: made,
            dialog,
            holder,
        });
        Some(dialog)
    }

    /// The dialogs with a layout in them, with the layout.
    pub fn dialogs(&self) -> impl Iterator<Item = (WidgetId, &ScriptedLayout)> {
        self.dialogs.iter().map(|view| (view.dialog, &view.layout))
    }

    /// Puts the body of every dialog where its card says it is (`Dialog::body_rect`), for the font the program draws
    /// with. The card rests in the middle of the dialog's own bounds whatever motion it is in.
    pub fn place_dialogs(&self, ui: &mut Ui, font: &horizon_graphics::Font) {
        for view in &self.dialogs {
            let Some(container) = ui.bounds(view.dialog) else {
                continue;
            };
            let Some(rect) = ui
                .get::<Dialog>(view.dialog)
                .map(|dialog| dialog.body_rect(font, container))
            else {
                continue;
            };
            if rect.is_empty() {
                continue;
            }
            let Some(mut style) = ui.style(view.holder).cloned() else {
                continue;
            };
            let position = rect.min() - container.min();
            if style.position != position || style.size != rect.size() {
                style.anchor = horizon_core::Origin::TopLeft;
                style.position = position;
                style.size = rect.size();
                ui.set_style(view.holder, style);
            }
        }
    }

    /// What an owner has on screen taken down as it is read again, its views and its windows (its pages close
    /// themselves), handing back the files and kinds of the views that were taken, for them to be put back on once it
    /// is started anew.
    pub fn forget_owner(&mut self, ui: &mut Ui, owner: &SharedOwner) -> Vec<(F, String)> {
        let taken: Vec<(F, String)> = self
            .views
            .iter()
            .filter(|(_, layout)| Rc::ptr_eq(layout.owner(), owner))
            .map(|(key, _)| key.clone())
            .collect();
        for key in &taken {
            if let Some(mut layout) = self.views.remove(key) {
                Self::take_down(ui, &mut layout);
            }
        }
        let mut index = self.windows.len();
        while index > 0 {
            index -= 1;
            if Rc::ptr_eq(self.windows[index].owner(), owner) {
                let mut layout = self.windows.remove(index);
                Self::take_down(ui, &mut layout);
            }
        }
        let mut index = self.dialogs.len();
        while index > 0 {
            index -= 1;
            if Rc::ptr_eq(self.dialogs[index].layout.owner(), owner) {
                let view = self.dialogs.remove(index);
                Self::take_down_dialog(ui, view);
            }
        }
        self.reported.remove(&owner_key(owner));
        taken
    }

    /// A dialog off the screen: its layout, the dialog, and the modal focus it held.
    fn take_down_dialog(ui: &mut Ui, mut view: DialogView) {
        view.layout.close(ui);
        view.layout.mark_closed();
        ui.set_modal(view.dialog, false);
        ui.remove(view.dialog);
    }

    /// The views a file had made for it taken away, as it closes.
    pub fn forget_file(&mut self, ui: &mut Ui, closing: &F) {
        let matching: Vec<(F, String)> = self
            .views
            .keys()
            .filter(|(file, _)| file == closing)
            .cloned()
            .collect();
        for key in matching {
            if let Some(mut layout) = self.views.remove(&key) {
                Self::take_down(ui, &mut layout);
            }
        }
    }

    fn take_down(ui: &mut Ui, layout: &mut ScriptedLayout) {
        layout.close(ui);
        if let Some(root) = layout.root() {
            ui.remove(root);
        }
        layout.mark_closed();
    }

    /// Every tick, what is on screen told how long it was (`on_tick`): the view `shown`, the page the panel `pages_in`
    /// is on and the windows that are up.
    pub fn update(
        &mut self,
        ui: &mut Ui,
        dt: f32,
        shown: Option<(&F, &str)>,
        pages_in: Option<WidgetId>,
    ) {
        if !self.any() {
            return;
        }
        let mut problems: Vec<(SharedOwner, String)> = Vec::new();

        if let Some((of, id)) = shown {
            if let Some(view) = self.views.get_mut(&(of.clone(), id.to_owned())) {
                Self::tick_one(ui, dt, view, &mut problems);
            }
        }

        let selected = pages_in.and_then(|tabs| {
            if !ui.is_visible(tabs) {
                return None;
            }
            ui.get::<TabPanel>(tabs)
                .map(|panel| (tabs, panel.selected()))
        });
        let mut closed_any = false;
        for page in &mut self.pages {
            let Some(root) = page.layout.root() else {
                continue;
            };
            let on_screen = selected.is_some_and(|(tabs, index)| {
                ui.children(tabs)
                    .and_then(|children| children.get(index))
                    .copied()
                    == Some(root)
            }) && ui.is_visible(root);
            if on_screen {
                Self::tick_one(ui, dt, &mut page.layout, &mut problems);
            }
            closed_any |= page.layout.closed();
        }
        if closed_any {
            let mut kept = Vec::with_capacity(self.pages.len());
            for mut page in std::mem::take(&mut self.pages) {
                if page.layout.closed() {
                    (page.changed)();
                } else {
                    kept.push(page);
                }
            }
            self.pages = kept;
        }

        for window in &mut self.windows {
            if window.root().is_some_and(|root| ui.is_visible(root)) {
                Self::tick_one(ui, dt, window, &mut problems);
            }
        }
        self.windows.retain(|window| !window.closed());

        for view in &mut self.dialogs {
            if !view.layout.closed() {
                Self::tick_one(ui, dt, &mut view.layout, &mut problems);
            }
        }
        // A layout that closed itself closes its dialog, which goes when it says it is gone.
        for view in &self.dialogs {
            if view.layout.closed() {
                if let Some(dialog) = ui.get_mut::<Dialog>(view.dialog) {
                    dialog.close();
                }
            }
        }

        for (owner, message) in problems {
            (self.problem)(message);
            if self.reported.insert(owner_key(&owner)) {
                let name = owner.borrow().name().to_owned();
                (self.failed)(&name);
            }
        }
    }

    fn tick_one(
        ui: &mut Ui,
        dt: f32,
        layout: &mut ScriptedLayout,
        problems: &mut Vec<(SharedOwner, String)>,
    ) {
        layout.tick(ui, dt);
        if let Some(message) = layout.take_error() {
            problems.push((Rc::clone(layout.owner()), message));
        }
    }

    /// Hands the actions widgets made to the layouts, a window that was closed taking its layout with it. What no
    /// layout has a handler for comes back.
    pub fn dispatch(
        &mut self,
        ui: &mut Ui,
        actions: impl IntoIterator<Item = (WidgetId, Action)>,
    ) -> Vec<(WidgetId, Action)> {
        let mut rest: Vec<(WidgetId, Action)> = actions.into_iter().collect();
        let mut problems: Vec<(SharedOwner, String)> = Vec::new();

        // A window that has gone has no more to say.
        rest.retain(|(widget, action)| {
            let closed = matches!(action, Action::Custom(name) if name == window_action::CLOSED);
            if !closed {
                return true;
            }
            for window in &mut self.windows {
                if window.root() == Some(*widget) {
                    window.close(ui);
                    return false;
                }
            }
            true
        });
        self.windows.retain(|window| !window.closed());

        // A dialog that is gone has no more to say, and lets go of the keyboard it held.
        let mut index = self.dialogs.len();
        while index > 0 {
            index -= 1;
            let dialog = self.dialogs[index].dialog;
            let gone = rest.iter().any(|(widget, action)| {
                *widget == dialog
                    && matches!(action, Action::Custom(name) if name == "dialog.closed")
            });
            if gone {
                rest.retain(|(widget, _)| *widget != dialog);
                let view = self.dialogs.remove(index);
                Self::take_down_dialog(ui, view);
            }
        }

        for layout in self
            .views
            .values_mut()
            .chain(self.pages.iter_mut().map(|page| &mut page.layout))
            .chain(self.windows.iter_mut())
            .chain(self.dialogs.iter_mut().map(|view| &mut view.layout))
        {
            rest = layout.dispatch(ui, rest);
            if let Some(message) = layout.take_error() {
                problems.push((Rc::clone(layout.owner()), message));
            }
        }
        // A handler can close its own window (`close()`), which is gone as the action is done, not a tick later.
        self.windows.retain(|window| !window.closed());
        for (owner, message) in problems {
            (self.problem)(message);
            if self.reported.insert(owner_key(&owner)) {
                let name = owner.borrow().name().to_owned();
                (self.failed)(&name);
            }
        }
        rest
    }

    /// A key handed to a view with what is held, `"shift+left"` first, then `"left"`. True if it took it.
    pub fn press(
        &mut self,
        ui: &mut Ui,
        view: Option<(&F, &str)>,
        key: &str,
        shift: bool,
        alt: bool,
    ) -> bool {
        let Some((of, id)) = view else {
            return false;
        };
        let Some(layout) = self.views.get_mut(&(of.clone(), id.to_owned())) else {
            return false;
        };
        let taken = layout.press(ui, key, shift, alt, false);
        if let Some(message) = layout.take_error() {
            let owner = Rc::clone(layout.owner());
            (self.problem)(message);
            if self.reported.insert(owner_key(&owner)) {
                let name = owner.borrow().name().to_owned();
                (self.failed)(&name);
            }
        }
        taken
    }
}

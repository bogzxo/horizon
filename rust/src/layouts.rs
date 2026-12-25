//! The layouts a scene shows over itself, worked out with the values of the game.
//!
//! A [`CanvasLayer`](crate::components2d::CanvasLayer) names a layout. The host of the scripts tells
//! [`SceneLayouts`] after every tick what the game knows, and the scene draws what came out of it, in 2D and over the
//! picture of a 3D world. A layout that changes while the game is paused is worked out with what was read last.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use horizon_input::{GamepadInput, Key, MouseButton};
use horizon_scene::{ComponentId, EntityId, Holders, World};
use horizon_ui::{Keys, Ui};
use horizon_ui::layout_script::{LayoutDocument, LayoutScope, LayoutTree, Reading, Said};

use crate::assets2d::SceneAssets;
use crate::components2d::CanvasLayer;
use crate::scene2d::EditorCamera2D;

/// So many frames a layout that reads the game waits for its scripts to run.
const PATIENCE: u32 = 120;

/// The layouts of the layers of a world, kept in its resources.
#[derive(Default)]
pub struct SceneLayouts {
    layers: Vec<Layer>,
    /// Who has a layer, kept from frame to frame.
    holders: Holders<CanvasLayer>,
    /// The frames that went by without scripts.
    waited: u32,
    /// Whether scripts run, so that somebody says what is in the game.
    played: bool,
    /// Whether there may be other layers than those known.
    look: bool,
    /// What was pressed and changed in them since the scripts were told.
    said: Vec<Said>,
    /// See [`take_used`](Self::take_used).
    used: Used,
    /// See [`be_deaf`](Self::be_deaf).
    deaf: bool,
}

/// The presses that did something in a layout, and all that a menu has to itself while it can be seen.
#[derive(Debug, Default)]
pub struct Used {
    pub keys: Vec<Key>,
    pub buttons: Vec<MouseButton>,
    pub pads: Vec<GamepadInput>,
}

struct Layer {
    entity: EntityId,
    id: ComponentId,
    path: String,
    order: i32,
    visible: bool,
    menu: bool,
    /// The document as it was last read without a mistake, and how often files had changed by then.
    document: Option<Arc<LayoutDocument>>,
    looked: Option<u64>,
    tree: Option<LayoutTree>,
    /// Another number for every other tree.
    revision: u64,
    /// What the game said to every path that was asked for.
    reads: RefCell<HashMap<String, Reading>>,
    /// The layouts it includes.
    files: RefCell<HashMap<String, Result<Arc<LayoutDocument>, String>>>,
    /// Whether scripts run in this world.
    played: bool,
    said: HashSet<String>,
    unsaid: Vec<String>,
}

/// One layout as it is now.
pub struct ShownLayout<'a> {
    pub layer: ComponentId,
    pub path: &'a str,
    pub tree: &'a LayoutTree,
    /// Another number whenever the tree is another one.
    pub revision: u64,
    /// Whether it has the keys, unless there is another menu over it.
    pub menu: bool,
}

impl SceneLayouts {
    /// The layouts that can be seen, the lowest first.
    pub fn shown(&self) -> impl Iterator<Item = ShownLayout<'_>> {
        let shown = self.layers.iter().filter(|layer| layer.visible);
        shown.filter_map(|layer| {
            let tree = layer.tree.as_ref()?;
            Some(ShownLayout { layer: layer.id, path: &layer.path, tree, revision: layer.revision, menu: layer.menu })
        })
    }

    /// Somebody pressed or changed something in a layout. The scripts hear of it in their next tick.
    pub(crate) fn hear(world: &mut World, said: Vec<Said>) {
        let layouts = world.resources.get_or_default::<Self>();
        // Without scripts nobody ever asks.
        if layouts.played {
            layouts.said.extend(said);
        }
    }

    /// What was pressed and changed since this was asked last, for the input of a tick.
    pub fn take_said(world: &mut World) -> Vec<Said> {
        world.resources.get_mut::<Self>().map(|layouts| std::mem::take(&mut layouts.said)).unwrap_or_default()
    }

    /// Notes which presses of this frame did something in `ui`.
    pub(crate) fn note_used(world: &mut World, ui: &Ui) {
        if ui.used_keys().is_empty() && ui.used_buttons().is_empty() {
            return;
        }
        let layouts = world.resources.get_or_default::<Self>();
        if layouts.played {
            layouts.used.keys.extend(ui.used_keys());
            layouts.used.buttons.extend(ui.used_buttons());
        }
    }

    /// The presses that did something in a layout since this was asked last, and what a menu has to itself now. They are
    /// over with that: a program gives them to `InputBinder::leave_out`, so that they don't reach the actions of the game.
    pub fn take_used(world: &mut World) -> Used {
        let Some(layouts) = world.resources.get_mut::<Self>() else { return Used::default() };
        let mut used = std::mem::take(&mut layouts.used);
        if layouts.shown().any(|shown| shown.menu) {
            used.keys.extend(Keys::OF_A_MENU);
            used.pads.extend(Keys::PAD_OF_A_MENU);
        }
        used
    }

    /// Whether the layouts take no notice of what is pressed, because a script waits for the next button.
    pub fn be_deaf(world: &mut World, deaf: bool) {
        if let Some(layouts) = world.resources.get_mut::<Self>() {
            layouts.deaf = deaf;
        }
    }

    pub(crate) fn is_deaf(&self) -> bool {
        self.deaf
    }

    /// Says that scripts run in this world. Until the first of them did, a layout that reads the game isn't shown.
    #[cfg(feature = "scripting")]
    pub(crate) fn play(world: &mut World) {
        world.resources.get_or_default::<Self>().played = true;
    }

    /// Looks for layers that were added or taken away before the next tick.
    #[cfg(feature = "scripting")]
    pub(crate) fn look_again(world: &mut World) {
        world.resources.get_or_default::<Self>().look = true;
    }

    /// Works the layouts out with what the game says now. Returns what was wrong and hasn't been said.
    #[cfg(feature = "scripting")]
    pub(crate) fn tell(world: &mut World, game: &dyn LayoutScope) -> Vec<String> {
        Self::with(world, |layouts, world, assets| {
            if std::mem::take(&mut layouts.look) {
                layouts.find(world);
            }
            layouts.place(world);
            for layer in layouts.layers.iter_mut().filter(|layer| layer.visible) {
                layer.load(assets);
                layer.evaluate(assets, Some(game));
            }
        })
    }

    /// Follows the layers and the files between two ticks. Returns what was wrong and hasn't been said.
    pub(crate) fn follow(world: &mut World) -> Vec<String> {
        Self::with(world, |layouts, world, assets| {
            layouts.find(world);
            layouts.place(world);
            let played = layouts.played;
            layouts.waited = if played { 0 } else { layouts.waited.saturating_add(1) };
            let waits = played || layouts.waited < PATIENCE;
            let edited = !played && world.resources.contains::<EditorCamera2D>();
            for layer in layouts.layers.iter_mut().filter(|layer| layer.visible) {
                layer.played = played;
                let changed = layer.load(assets);
                if !changed && layer.tree.is_some() {
                    continue;
                }
                let reads = layer.document.as_ref().is_some_and(|document| document.reads_the_game());
                if reads && edited {
                    layer.preview(assets);
                } else if !reads || !waits || layer.tree.is_some() {
                    layer.evaluate(assets, None);
                }
            }
        })
    }

    fn with(world: &mut World, act: impl FnOnce(&mut Self, &World, &SceneAssets)) -> Vec<String> {
        let mut layouts = std::mem::take(world.resources.get_or_default::<Self>());
        match SceneAssets::of(world).cloned() {
            Some(assets) => act(&mut layouts, world, &assets),
            None => layouts.layers.clear(),
        }
        let problems = layouts.layers.iter_mut().flat_map(|layer| layer.unsaid.drain(..)).collect();
        world.resources.insert(layouts);
        problems
    }

    /// Brings the list of the layers up to what is in the world.
    fn find(&mut self, world: &World) {
        let mut known: HashMap<_, _> = self.layers.drain(..).map(|layer| (layer.id, layer)).collect();
        for (entity, parts) in self.holders.find(world) {
            for info in parts.component_infos() {
                let Some(layer) = world.component::<CanvasLayer>(info.id) else { continue };
                if layer.layout_path.is_empty() {
                    continue;
                }
                let known = known.remove(&info.id).filter(|known| known.path == layer.layout_path);
                self.layers.push(known.unwrap_or_else(|| Layer::new(entity, info.id, &layer.layout_path)));
            }
        }
    }

    /// Which layers can be seen, and in which order.
    fn place(&mut self, world: &World) {
        for layer in &mut self.layers {
            let known = world.component::<CanvasLayer>(layer.id).filter(|known| known.visible);
            let on = world
                .entity(layer.entity)
                .is_some_and(|entity| entity.component_infos().any(|info| info.id == layer.id && info.enabled));
            layer.visible = known.is_some() && on && world.hierarchy_enabled(layer.entity);
            layer.order = known.map_or(layer.order, |known| known.order);
            layer.menu = known.is_some_and(|known| known.menu);
        }
        if !self.layers.is_sorted_by_key(|layer| layer.order) {
            self.layers.sort_by_key(|layer| layer.order);
        }
    }
}

impl Layer {
    fn new(entity: EntityId, id: ComponentId, path: &str) -> Self {
        Self {
            entity,
            id,
            path: path.to_owned(),
            order: 0,
            visible: false,
            menu: false,
            document: None,
            looked: None,
            tree: None,
            revision: 0,
            reads: RefCell::default(),
            files: RefCell::default(),
            played: false,
            said: HashSet::new(),
            unsaid: vec![],
        }
    }

    /// Reads the file if it isn't known or anything has changed. Returns whether it did. With a mistake in it the
    /// layout from before stays.
    fn load(&mut self, assets: &SceneAssets) -> bool {
        let changes = assets.assets().changes();
        if self.looked == Some(changes) {
            return false;
        }
        self.looked = Some(changes);
        self.files.get_mut().clear();
        self.said.clear();
        match assets.layout(&self.path) {
            Ok(document) => self.document = Some(document),
            Err(error) => self.say(error),
        }
        true
    }

    /// Works the layout out with what the game says, or with what it said last.
    fn evaluate(&mut self, assets: &SceneAssets, game: Option<&dyn LayoutScope>) {
        let Some(document) = self.document.clone() else { return };
        // Between two ticks it isn't the layout's fault that something wasn't asked for yet.
        let tell = game.is_some() || !self.played;
        let evaluated = document.evaluate(&self.scope(assets, game));
        self.keep(evaluated, tell);
    }

    /// Works the layout out with the values of its `@preview`, for a scene that is edited and not played.
    fn preview(&mut self, assets: &SceneAssets) {
        let Some(document) = self.document.clone() else { return };
        let evaluated = document.preview(&|path| self.scope(assets, None).file(path));
        self.keep(evaluated, true);
    }

    fn scope<'a>(&'a self, assets: &'a SceneAssets, game: Option<&'a dyn LayoutScope>) -> Scope<'a> {
        let folder = self.path.rfind('/').map_or("", |end| &self.path[..=end]);
        Scope { game, reads: &self.reads, files: &self.files, assets, folder }
    }

    fn keep(&mut self, evaluated: Result<LayoutTree, String>, tell: bool) {
        match evaluated {
            Ok(tree) => {
                if tell {
                    tree.problems.iter().for_each(|problem| self.say(format!("{}:{problem}", self.path)));
                }
                if self.tree.as_ref().is_none_or(|was| was.root != tree.root) {
                    self.revision += 1;
                    self.tree = Some(tree);
                }
            }
            Err(error) => self.say(format!("{}:{error}", self.path)),
        }
    }

    fn say(&mut self, problem: String) {
        if self.said.insert(problem.clone()) {
            self.unsaid.push(problem);
        }
    }
}

/// What a layout is asked for, by the game if it is there, and by what it said before if not.
struct Scope<'a> {
    game: Option<&'a dyn LayoutScope>,
    reads: &'a RefCell<HashMap<String, Reading>>,
    files: &'a RefCell<HashMap<String, Result<Arc<LayoutDocument>, String>>>,
    assets: &'a SceneAssets,
    folder: &'a str,
}

impl LayoutScope for Scope<'_> {
    fn known(&self, path: &str) -> Option<Reading> {
        match self.game {
            Some(_) => None,
            None => self.reads.borrow().get(path).cloned(),
        }
    }
    fn root(&self, name: &str) -> Option<Reading> {
        self.game?.root(name)
    }
    fn member(&self, of: usize, name: &str) -> Result<Reading, String> {
        self.game.map_or(Err(String::new()), |game| game.member(of, name))
    }
    fn query(&self, tag: &str) -> Option<Reading> {
        self.game?.query(tag)
    }
    fn read(&self, path: &str, value: &Reading) {
        let value = match value {
            Reading::Handle(_) => return,
            // Only how many there are can be known later.
            Reading::List(items) if items.iter().any(|item| matches!(item, Reading::Handle(_))) => {
                Reading::List(vec![Reading::Null; items.len()])
            }
            value => value.clone(),
        };
        let mut reads = self.reads.borrow_mut();
        match reads.get_mut(path) {
            Some(known) => *known = value,
            None => {
                reads.insert(path.to_owned(), value);
            }
        }
    }
    fn file(&self, path: &str) -> Result<Arc<LayoutDocument>, String> {
        let mut files = self.files.borrow_mut();
        if let Some(known) = files.get(path) {
            return known.clone();
        }
        let read = self.assets.layout(&format!("{}{path}", self.folder));
        files.insert(path.to_owned(), read.clone());
        read
    }
}

//! The scene tree: the world as a tree the UI's `TreeView` shows (`SceneTreeView`).
//!
//! The world at the top, its entities under it with the components of every entity listed in
//! front of its children. What is switched off says so in its detail text. The tree is
//! walked again a few times a second ([`REFRESH`]) so nothing changes under it, and a
//! node lives as long as what it stands for does, so what is open stays open and the
//! selection stays where it was.

use std::collections::{HashMap, HashSet};

use horizon_scene::{EntityId, World};
use horizon_ui::tree::{TreeNode, TreeNodeId, TreeView};

use crate::inspect2d::inspector::{Inspector, Target};

/// Seconds between two walks of the world.
pub const REFRESH: f32 = 0.25;

/// Past this many rows the rest are left out, with a row saying so (`MOST_ROWS`).
pub const MOST_ROWS: usize = 4000;

/// Marks a node of the tree with what it stands for, kept in `TreeNode::tag`.
const ROW_TAG_WORLD: &str = "world";

/// The tree of a world, kept in step with it.
#[derive(Default)]
pub struct SceneTree {
    tree: TreeView,
    nodes: HashMap<Target, TreeNodeId>,
    targets: HashMap<TreeNodeId, Target>,
    more: Option<TreeNodeId>,
    timer: f32,
    started: bool,
    rows: usize,
}

impl SceneTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// The model, for a `TreeWidget`.
    pub fn view(&self) -> &TreeView {
        &self.tree
    }

    pub fn view_mut(&mut self) -> &mut TreeView {
        &mut self.tree
    }

    /// How many rows there are right now, for the title of the panel.
    pub fn count(&self) -> usize {
        self.rows
    }

    /// What a node stands for.
    pub fn target_of(&self, node: TreeNodeId) -> Option<Target> {
        self.targets.get(&node).copied()
    }

    pub fn node_of(&self, target: Target) -> Option<TreeNodeId> {
        self.nodes.get(&target).copied()
    }

    /// What is selected in the tree.
    pub fn selected(&self) -> Option<Target> {
        self.tree.selected().and_then(|n| self.target_of(n))
    }

    /// Selects something in the tree, opening it up on the way.
    pub fn select(&mut self, target: Option<Target>) {
        match target.and_then(|t| self.nodes.get(&t).copied()) {
            Some(node) => {
                self.tree.select_and_reveal(node);
            }
            None => self.tree.clear_selection(),
        }
    }

    /// Opens the tree down to something, for whatever was selected from somewhere else
    /// (`Reveal`).
    pub fn reveal(&mut self, target: Target) {
        if let Some(node) = self.nodes.get(&target).copied() {
            self.tree.reveal(node);
        }
    }

    /// Folds everything away but the world (`FoldAll`).
    pub fn fold_all(&mut self) {
        self.tree.collapse_all();
        if let Some(root) = self.nodes.get(&Target::World).copied() {
            self.tree.expand(root);
        }
    }

    /// Walks the world again when it is time to, and returns whether it did.
    pub fn update(
        &mut self,
        dt: f32,
        world: &World,
        inspector: &Inspector,
        scene_name: &str,
    ) -> bool {
        self.timer -= dt;
        if self.started && self.timer > 0.0 {
            return false;
        }
        self.timer = REFRESH;
        self.walk(world, inspector, scene_name);
        true
    }

    /// Walks the world now.
    pub fn walk(&mut self, world: &World, inspector: &Inspector, scene_name: &str) {
        let mut seen: HashSet<Target> = HashSet::new();
        let mut rows = 0usize;
        let mut truncated = false;

        let root = self.ensure(Target::World);
        let root_text = inspector
            .describe(world, Target::World, scene_name)
            .map_or_else(|| "World".to_owned(), |d| d.name);
        if let Some(node) = self.tree.node_mut(root) {
            node.text = root_text;
            node.detail = "World".to_owned();
            node.tag = Some(ROW_TAG_WORLD.to_owned());
            node.bold = true;
        }
        seen.insert(Target::World);
        rows += 1;
        if !self.started {
            self.started = true;
            self.tree.expand(root);
        }

        let mut children = Vec::new();
        for &entity in world.roots() {
            self.visit(
                world,
                inspector,
                entity,
                &mut seen,
                &mut rows,
                &mut truncated,
                &mut children,
            );
        }
        if truncated {
            let more = match self.more {
                Some(m) if self.tree.node(m).is_some() => m,
                _ => {
                    let m = self
                        .tree
                        .create_node("... and more. Collapse an entity to see them");
                    self.more = Some(m);
                    m
                }
            };
            children.push(more);
        } else if let Some(m) = self.more.take() {
            self.tree.remove_node(m);
        }
        self.set_children(root, children);

        // What is not met any more goes, with its place in the tree
        let gone: Vec<Target> = self
            .nodes
            .keys()
            .copied()
            .filter(|t| !seen.contains(t))
            .collect();
        for target in gone {
            if let Some(node) = self.nodes.remove(&target) {
                self.targets.remove(&node);
                // what was under it may have moved elsewhere, it is not taken along
                if let Some(n) = self.tree.node_mut(node) {
                    n.children.clear();
                }
                self.tree.remove_node(node);
            }
        }
        self.tree.add_root(root);
        self.rows = rows;
        self.tree.refresh_visible();
    }

    fn ensure(&mut self, target: Target) -> TreeNodeId {
        if let Some(node) = self.nodes.get(&target) {
            return *node;
        }
        let id = self.tree.alloc_id();
        self.tree.insert_node(TreeNode::new(id, String::new()));
        self.nodes.insert(target, id);
        self.targets.insert(id, target);
        id
    }

    fn set_children(&mut self, parent: TreeNodeId, children: Vec<TreeNodeId>) {
        for child in &children {
            if let Some(node) = self.tree.node_mut(*child) {
                node.parent = Some(parent);
            }
        }
        if let Some(node) = self.tree.node_mut(parent) {
            node.children = children;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn visit(
        &mut self,
        world: &World,
        inspector: &Inspector,
        entity: EntityId,
        seen: &mut HashSet<Target>,
        rows: &mut usize,
        truncated: &mut bool,
        siblings: &mut Vec<TreeNodeId>,
    ) {
        if *rows >= MOST_ROWS {
            *truncated = true;
            return;
        }
        let Some(data) = world.entity(entity) else {
            return;
        };
        let target = Target::Entity(entity);
        let node = self.ensure(target);
        seen.insert(target);
        *rows += 1;

        let name = if data.name.is_empty() {
            "Entity"
        } else {
            data.name.as_str()
        };
        let mut detail = if data.name.is_empty() {
            String::new()
        } else {
            "Entity".to_owned()
        };
        if !data.enabled {
            detail = if detail.is_empty() {
                "off".to_owned()
            } else {
                format!("{detail}, disabled")
            };
        }
        let mut kids = Vec::new();

        // The components come before the children, they are what does the work
        for info in data.component_infos() {
            let id = info.id;
            if *rows >= MOST_ROWS {
                *truncated = true;
                break;
            }
            let ct = Target::Component(id);
            let cn = self.ensure(ct);
            seen.insert(ct);
            *rows += 1;
            let described = inspector.describe(world, ct, "");
            if let Some(n) = self.tree.node_mut(cn) {
                n.text = described.map_or_else(|| "Component".to_owned(), |d| d.name);
                n.badge = "component".to_owned();
                n.detail = if info.enabled {
                    String::new()
                } else {
                    "off".to_owned()
                };
                n.tag = Some("component".to_owned());
                n.expandable = false;
            }
            kids.push(cn);
        }
        for &child in data.children() {
            self.visit(world, inspector, child, seen, rows, truncated, &mut kids);
        }

        if let Some(n) = self.tree.node_mut(node) {
            n.text = name.to_owned();
            n.detail = detail;
            n.tag = Some("entity".to_owned());
            n.bold = false;
        }
        self.set_children(node, kids);
        siblings.push(node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_scene::Component;

    struct Marker;
    impl Component for Marker {}

    #[test]
    fn the_world_is_a_tree_with_components_before_children() {
        let mut world = World::new();
        let parent = world.spawn("Parent");
        world.spawn_child(parent, "Child").unwrap();
        world.add(parent, Marker);
        let inspector = Inspector::new();
        let mut tree = SceneTree::new();
        tree.walk(&world, &inspector, "Main");

        let root = tree.node_of(Target::World).unwrap();
        assert_eq!(tree.view().node(root).unwrap().text, "Main");
        let parent_node = tree.node_of(Target::Entity(parent)).unwrap();
        let kids = tree.view().node(parent_node).unwrap().children.clone();
        assert_eq!(
            tree.target_of(kids[0])
                .map(|t| matches!(t, Target::Component(_))),
            Some(true)
        );
        assert!(tree.count() >= 3);
    }

    #[test]
    fn what_is_gone_leaves_the_tree_and_the_selection_survives_a_walk() {
        let mut world = World::new();
        let a = world.spawn("A");
        let b = world.spawn("B");
        let inspector = Inspector::new();
        let mut tree = SceneTree::new();
        tree.walk(&world, &inspector, "");
        tree.select(Some(Target::Entity(a)));
        world.destroy(b);
        tree.walk(&world, &inspector, "");
        assert_eq!(tree.selected(), Some(Target::Entity(a)));
        assert!(tree.node_of(Target::Entity(b)).is_none());
    }
}

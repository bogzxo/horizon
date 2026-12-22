//! Which nodes of a tree have to be laid out again, so a change to one row of a list doesn't measure the whole UI.

use crate::Style;
use std::collections::HashMap;
use std::hash::Hash;

/// How much of a node's layout is out of date.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dirty {
    /// Nothing changed since it was laid out.
    #[default]
    Clean,
    /// Its children have to be put in their places again, the size it asked for is still right.
    Arrange,
    /// The size it asks for may have changed, so it is measured again and so is whatever sizes itself by it.
    Measure,
}

/// Whether a change inside the node can't change the size it asks its parent for: it has a size of its own on both
/// axes. A change that needs measuring stops there; the parent has no reason to measure again.
pub fn is_relayout_boundary(style: &Style) -> bool {
    style.size.x > 0.0 && style.size.y > 0.0
}

#[derive(Clone, Copy, Debug)]
struct Node<K> {
    parent: Option<K>,
    boundary: bool,
    dirty: Dirty,
    /// When the node joined the tree, to give the dirty ones back in the order they were made.
    order: u64,
}

/// The dirty state of a tree of nodes, by whatever the tree knows its nodes by.
///
/// A node says [`Invalidation::invalidate`] when something about it changed. A change to the size a node asks for
/// is passed on to its parents, up to the first [relayout boundary](is_relayout_boundary); the node with that
/// boundary is itself measured again. [`Invalidation::roots`] then names the topmost nodes that have to be laid out
/// again, and everything under them that is [`Dirty::Clean`] can keep what it measured.
#[derive(Clone, Debug)]
pub struct Invalidation<K> {
    nodes: HashMap<K, Node<K>>,
    next_order: u64,
}

impl<K> Default for Invalidation<K> {
    fn default() -> Self {
        Self {
            nodes: HashMap::new(),
            next_order: 0,
        }
    }
}

impl<K: Copy + Eq + Hash> Invalidation<K> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether every node is up to date.
    pub fn is_clean(&self) -> bool {
        self.nodes.values().all(|node| node.dirty == Dirty::Clean)
    }

    /// How many nodes there are.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn contains(&self, id: K) -> bool {
        self.nodes.contains_key(&id)
    }

    /// Adds a node, which has never been laid out and so is out of date. Adding one that is there moves it.
    pub fn insert(&mut self, id: K, parent: Option<K>, boundary: bool) {
        if self.nodes.contains_key(&id) {
            self.set_parent(id, parent);
            self.set_boundary(id, boundary);
            self.invalidate(id, Dirty::Measure);
            return;
        }
        let order = self.next_order;
        self.next_order += 1;
        self.nodes.insert(
            id,
            Node {
                parent,
                boundary,
                dirty: Dirty::Clean,
                order,
            },
        );
        self.invalidate(id, Dirty::Measure);
    }

    /// Takes a node out. Its parent is measured again, it may have been what the parent's size came from.
    /// The children of the node are the caller's to take out.
    pub fn remove(&mut self, id: K) {
        if let Some(node) = self.nodes.remove(&id) {
            if let Some(parent) = node.parent {
                self.invalidate(parent, Dirty::Measure);
            }
        }
    }

    /// Moves a node under another one (or to the top). Both parents are measured again.
    pub fn set_parent(&mut self, id: K, parent: Option<K>) {
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let old = node.parent;
        if old == parent {
            return;
        }
        node.parent = parent;
        if let Some(old) = old {
            self.invalidate(old, Dirty::Measure);
        }
        if let Some(parent) = parent {
            self.invalidate(parent, Dirty::Measure);
        }
        self.invalidate(id, Dirty::Measure);
    }

    /// Says whether the node is a relayout boundary, see [`is_relayout_boundary`]. A node that stops being one
    /// is measured again, its parent may have to be.
    pub fn set_boundary(&mut self, id: K, boundary: bool) {
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        if node.boundary != boundary {
            node.boundary = boundary;
            self.invalidate(id, Dirty::Measure);
        }
    }

    /// Says a node changed. Returns whether it or anything above it is out of date that wasn't already.
    pub fn invalidate(&mut self, id: K, dirty: Dirty) -> bool {
        if dirty == Dirty::Clean {
            return false;
        }
        let mut changed = false;
        let mut at = Some(id);
        // A tree has no loop, a cycle someone made by mistake mustn't hang the layout
        let mut steps = self.nodes.len() + 1;
        while let Some(current) = at {
            let Some(node) = self.nodes.get_mut(&current) else {
                break;
            };
            if node.dirty < dirty {
                node.dirty = dirty;
                changed = true;
            }
            // Only a change of the size that is asked for goes to the parent, and not past a node whose size is fixed.
            if dirty != Dirty::Measure || node.boundary {
                break;
            }
            at = node.parent;
            steps -= 1;
            if steps == 0 {
                break;
            }
        }
        changed
    }

    /// How out of date a node is, `Clean` for one that isn't there.
    pub fn dirty(&self, id: K) -> Dirty {
        self.nodes.get(&id).map_or(Dirty::Clean, |node| node.dirty)
    }

    /// Whether a node has to be measured again.
    pub fn needs_measure(&self, id: K) -> bool {
        self.dirty(id) == Dirty::Measure
    }

    /// Whether a node's children have to be placed again, because it was measured again or asked for it.
    pub fn needs_arrange(&self, id: K) -> bool {
        self.dirty(id) != Dirty::Clean
    }

    /// The topmost nodes that are out of date, in the order they joined the tree. Laying out each from its old
    /// bounds brings every node under it up to date, the ones that are clean keeping what they measured.
    pub fn roots(&self) -> Vec<K> {
        let mut roots: Vec<(u64, K)> = self
            .nodes
            .iter()
            .filter(|(_, node)| node.dirty != Dirty::Clean)
            .filter(|(id, node)| !self.dirty_above(**id, node))
            .map(|(id, node)| (node.order, *id))
            .collect();
        roots.sort_by_key(|(order, _)| *order);
        roots.into_iter().map(|(_, id)| id).collect()
    }

    fn dirty_above(&self, id: K, node: &Node<K>) -> bool {
        let mut at = node.parent;
        let mut steps = self.nodes.len();
        while let Some(parent) = at {
            if parent == id || steps == 0 {
                return false;
            }
            let Some(above) = self.nodes.get(&parent) else {
                return false;
            };
            if above.dirty != Dirty::Clean {
                return true;
            }
            at = above.parent;
            steps -= 1;
        }
        false
    }

    /// Says a node is up to date, laid out as it is now.
    pub fn mark_clean(&mut self, id: K) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.dirty = Dirty::Clean;
        }
    }

    /// Says every node is up to date.
    pub fn mark_all_clean(&mut self) {
        for node in self.nodes.values_mut() {
            node.dirty = Dirty::Clean;
        }
    }
}

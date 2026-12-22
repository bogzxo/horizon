//! A tree of splits, the way a terminal's tab is divided into panes (Micro's splits, Windows Terminal's
//! panes, vim's windows): the port of the C# `SplitTree<T>`.
//!
//! A leaf holds one thing, a split holds two nodes side by side or one over the other with a ratio between
//! them, and splitting a leaf puts a new split where the leaf was with the leaf and the newcomer in it.
//! Closing a leaf has its sibling take the split's place. [`SplitTree::layout`] hands every node its
//! rectangle out of one for the whole, with a gap between neighbours, and [`SplitTree::neighbour`] finds
//! what is to the left, right, over or under a leaf by where it was laid out, which is what the keys that
//! move the focus want. Nothing in here draws.
//!
//! The nodes live in an arena and are named by [`NodeId`], so the tree is plain safe Rust with no
//! reference cycles. A removed node's id is never given to another one, a stale id is simply not found.

use horizon_core::Rect;

/// Which way a split divides its room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitOrientation {
    /// The two halves next to each other, left and right.
    Horizontal,
    /// The two halves one over the other, top and bottom.
    Vertical,
}

/// Which way to look for a neighbour, see [`SplitTree::neighbour`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitDirection {
    Left,
    Right,
    Up,
    Down,
}

/// A node of a [`SplitTree`], by number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(usize);

#[derive(Clone, Debug)]
enum Kind<T> {
    Leaf(T),
    Split {
        orientation: SplitOrientation,
        first: NodeId,
        second: NodeId,
    },
}

#[derive(Clone, Debug)]
struct Node<T> {
    kind: Kind<T>,
    parent: Option<NodeId>,
    ratio: f32,
    animating: bool,
    bounds: Rect,
}

/// A tree of splits holding things of type `T` in its leaves.
#[derive(Clone, Debug)]
pub struct SplitTree<T> {
    nodes: Vec<Option<Node<T>>>,
    root: Option<NodeId>,
    count: usize,
}

impl<T> Default for SplitTree<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> SplitTree<T> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            nodes: Vec::new(),
            root: None,
            count: 0,
        }
    }

    /// The top of the tree, `None` while it is empty.
    #[must_use]
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// How many leaves there are, kept as they come and go.
    #[must_use]
    pub fn count(&self) -> usize {
        self.count
    }

    fn node(&self, id: NodeId) -> Option<&Node<T>> {
        self.nodes.get(id.0).and_then(Option::as_ref)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node<T>> {
        self.nodes.get_mut(id.0).and_then(Option::as_mut)
    }

    fn push(&mut self, node: Node<T>) -> NodeId {
        self.nodes.push(Some(node));
        NodeId(self.nodes.len() - 1)
    }

    /// What a leaf holds, `None` for a split or a node that isn't in the tree.
    #[must_use]
    pub fn content(&self, id: NodeId) -> Option<&T> {
        match &self.node(id)?.kind {
            Kind::Leaf(content) => Some(content),
            Kind::Split { .. } => None,
        }
    }

    pub fn content_mut(&mut self, id: NodeId) -> Option<&mut T> {
        match &mut self.node_mut(id)?.kind {
            Kind::Leaf(content) => Some(content),
            Kind::Split { .. } => None,
        }
    }

    #[must_use]
    pub fn is_leaf(&self, id: NodeId) -> bool {
        self.content(id).is_some()
    }

    /// The split above a node, `None` for the root.
    #[must_use]
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.node(id)?.parent
    }

    /// The two halves of a split, the first on the left or the top.
    #[must_use]
    pub fn children(&self, id: NodeId) -> Option<(NodeId, NodeId)> {
        match self.node(id)?.kind {
            Kind::Split { first, second, .. } => Some((first, second)),
            Kind::Leaf(_) => None,
        }
    }

    /// Which way a split is divided, `None` for a leaf.
    #[must_use]
    pub fn orientation(&self, id: NodeId) -> Option<SplitOrientation> {
        match self.node(id)?.kind {
            Kind::Split { orientation, .. } => Some(orientation),
            Kind::Leaf(_) => None,
        }
    }

    /// How much of the room the first half of a split takes, 0 to 1. Half unless somebody dragged the edge.
    #[must_use]
    pub fn ratio(&self, id: NodeId) -> f32 {
        self.node(id).map_or(0.5, |n| n.ratio)
    }

    pub fn set_ratio(&mut self, id: NodeId, ratio: f32) {
        if let Some(node) = self.node_mut(id) {
            node.ratio = if ratio.is_finite() {
                ratio.clamp(0.0, 1.0)
            } else {
                0.5
            };
        }
    }

    /// Whether a tween is moving its ratio (a split sliding open or shut), the halves then go under the
    /// least a pane is given.
    #[must_use]
    pub fn animating(&self, id: NodeId) -> bool {
        self.node(id).is_some_and(|n| n.animating)
    }

    pub fn set_animating(&mut self, id: NodeId, animating: bool) {
        if let Some(node) = self.node_mut(id) {
            node.animating = animating;
        }
    }

    /// Where a node was last laid out, see [`layout`](Self::layout).
    #[must_use]
    pub fn bounds(&self, id: NodeId) -> Rect {
        self.node(id).map_or(Rect::ZERO, |n| n.bounds)
    }

    /// Every leaf under a node, left to right and top to bottom.
    #[must_use]
    pub fn leaves_under(&self, id: NodeId) -> Vec<NodeId> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            match self.node(id).map(|n| &n.kind) {
                Some(Kind::Leaf(_)) => out.push(id),
                Some(Kind::Split { first, second, .. }) => {
                    stack.push(*second);
                    stack.push(*first);
                }
                None => {}
            }
        }
        out
    }

    /// Every leaf, left to right and top to bottom.
    #[must_use]
    pub fn leaves(&self) -> Vec<NodeId> {
        self.root
            .map_or_else(Vec::new, |root| self.leaves_under(root))
    }

    /// The leaf holding something that `is` says is it, `None` when nothing does.
    #[must_use]
    pub fn find_by(&self, is: impl Fn(&T) -> bool) -> Option<NodeId> {
        self.leaves()
            .into_iter()
            .find(|id| self.content(*id).is_some_and(&is))
    }

    /// Puts the first thing in, the tree being empty. The only way in while there is nothing to split,
    /// `None` when the tree already has something in it (split a leaf of it instead).
    pub fn add(&mut self, content: T) -> Option<NodeId> {
        if self.root.is_some() {
            return None;
        }
        let id = self.push(Node {
            kind: Kind::Leaf(content),
            parent: None,
            ratio: 0.5,
            animating: false,
            bounds: Rect::ZERO,
        });
        self.root = Some(id);
        self.count = 1;
        Some(id)
    }

    /// Divides a leaf, the newcomer going on the right or under it (or the left and over it with
    /// `before`), and says which leaf the newcomer is in. The new split starts with the room shared
    /// evenly, or with the share given to the newcomer (0 for a split that is to slide open). `None` when
    /// `leaf` isn't a leaf of the tree.
    pub fn split(
        &mut self,
        leaf: NodeId,
        orientation: SplitOrientation,
        content: T,
        before: bool,
        share: f32,
    ) -> Option<NodeId> {
        if !self.is_leaf(leaf) {
            return None;
        }
        let share = if share.is_finite() { share } else { 0.5 };
        let parent = self.node(leaf)?.parent;
        let bounds = self.node(leaf)?.bounds;
        let added = self.push(Node {
            kind: Kind::Leaf(content),
            parent: None,
            ratio: 0.5,
            animating: false,
            bounds: Rect::ZERO,
        });
        let (first, second) = if before { (added, leaf) } else { (leaf, added) };
        let split = self.push(Node {
            kind: Kind::Split {
                orientation,
                first,
                second,
            },
            parent,
            ratio: (if before { share } else { 1.0 - share }).clamp(0.0, 1.0),
            animating: false,
            bounds,
        });
        self.node_mut(added)?.parent = Some(split);
        self.node_mut(leaf)?.parent = Some(split);
        self.replace(parent, leaf, split);
        self.count += 1;
        Some(added)
    }

    /// Takes a leaf out, its sibling taking the whole of their split, and gives back what it held.
    /// `None` if it isn't a leaf of the tree.
    pub fn remove(&mut self, leaf: NodeId) -> Option<T> {
        if !self.is_leaf(leaf) {
            return None;
        }
        let parent = self.node(leaf)?.parent;
        let removed = self.nodes.get_mut(leaf.0)?.take()?;
        self.count -= 1;
        let Kind::Leaf(content) = removed.kind else {
            return None;
        };
        let Some(split) = parent else {
            self.root = None;
            return Some(content);
        };
        let (first, second) = self.children(split)?;
        let sibling = if first == leaf { second } else { first };
        let grand = self.node(split)?.parent;
        // The sibling takes the room the split had
        let bounds = self.node(split)?.bounds;
        self.replace(grand, split, sibling);
        if let Some(node) = self.node_mut(sibling) {
            node.bounds = bounds;
        }
        self.nodes[split.0] = None;
        Some(content)
    }

    fn replace(&mut self, parent: Option<NodeId>, old: NodeId, with: NodeId) {
        match parent {
            None => self.root = Some(with),
            Some(parent) => {
                if let Some(Node {
                    kind: Kind::Split { first, second, .. },
                    ..
                }) = self.node_mut(parent)
                {
                    if *first == old {
                        *first = with;
                    } else {
                        *second = with;
                    }
                }
            }
        }
        if let Some(node) = self.node_mut(with) {
            node.parent = parent;
        }
    }

    /// Two leaves' contents swapped, each pane taking the other's place and room.
    pub fn swap(&mut self, a: NodeId, b: NodeId) {
        if a == b || !self.is_leaf(a) || !self.is_leaf(b) {
            return;
        }
        let (lo, hi) = if a.0 < b.0 { (a.0, b.0) } else { (b.0, a.0) };
        let (left, right) = self.nodes.split_at_mut(hi);
        if let (Some(x), Some(y)) = (left[lo].as_mut(), right[0].as_mut()) {
            std::mem::swap(&mut x.kind, &mut y.kind);
        }
    }

    /// Hands every node its rectangle out of one for the whole tree, `gap` wide between neighbours
    /// (where the edge is dragged). A half never gets less than `least` on the axis of its split while
    /// there is room for two of that.
    pub fn layout(&mut self, whole: Rect, gap: f32, least: f32) {
        if let Some(root) = self.root {
            self.layout_node(root, whole, gap, least);
        }
    }

    fn layout_node(&mut self, id: NodeId, area: Rect, gap: f32, least: f32) {
        let Some(node) = self.node_mut(id) else {
            return;
        };
        node.bounds = area;
        let (orientation, first, second, ratio, animating) = match node.kind {
            Kind::Leaf(_) => return,
            Kind::Split {
                orientation,
                first,
                second,
            } => (orientation, first, second, node.ratio, node.animating),
        };
        let across = orientation == SplitOrientation::Horizontal;
        let length = (if across { area.width } else { area.height }) - gap;
        let mut size = (length * ratio).round();
        size = if length >= least * 2.0 && !animating {
            size.clamp(least, length - least)
        } else {
            size.clamp(0.0, length.max(0.0))
        };
        let (a, b) = if across {
            (
                Rect::new(area.x, area.y, size, area.height),
                Rect::new(
                    area.x + size + gap,
                    area.y,
                    (area.width - size - gap).max(0.0),
                    area.height,
                ),
            )
        } else {
            // The first half is the top one
            (
                Rect::new(area.x, area.y, area.width, size),
                Rect::new(
                    area.x,
                    area.y + size + gap,
                    area.width,
                    (area.height - size - gap).max(0.0),
                ),
            )
        };
        self.layout_node(first, a, gap, least);
        self.layout_node(second, b, gap, least);
    }

    /// The nearest split above a leaf whose edge is on the given side of it, with which half the leaf is
    /// in: the split a drag of that edge of the leaf changes the ratio of, `None` when the leaf is
    /// against the outside there.
    #[must_use]
    pub fn edge_owner(&self, leaf: NodeId, side: SplitDirection) -> Option<(NodeId, bool)> {
        let across = matches!(side, SplitDirection::Left | SplitDirection::Right);
        let want_first = matches!(side, SplitDirection::Right | SplitDirection::Down);
        let mut node = leaf;
        while let Some(parent) = self.node(node)?.parent {
            let (first, _) = self.children(parent)?;
            let in_first = first == node;
            let horizontal = self.orientation(parent)? == SplitOrientation::Horizontal;
            if horizontal == across && in_first == want_first {
                return Some((parent, in_first));
            }
            node = parent;
        }
        None
    }

    /// The leaf next to one in a direction, by where they were laid out, the one that overlaps it most
    /// along the edge. `None` at the outside.
    #[must_use]
    pub fn neighbour(&self, leaf: NodeId, direction: SplitDirection) -> Option<NodeId> {
        let from = self.bounds(leaf);
        let mut best: Option<NodeId> = None;
        let (mut best_overlap, mut best_distance) = (-1.0f32, f32::MAX);
        for other in self.leaves() {
            if other == leaf {
                continue;
            }
            let to = self.bounds(other);
            let (distance, overlap) = match direction {
                SplitDirection::Left => (
                    from.x - to.right(),
                    overlap(from.y, from.bottom(), to.y, to.bottom()),
                ),
                SplitDirection::Right => (
                    to.x - from.right(),
                    overlap(from.y, from.bottom(), to.y, to.bottom()),
                ),
                SplitDirection::Up => (
                    from.y - to.bottom(),
                    overlap(from.x, from.right(), to.x, to.right()),
                ),
                SplitDirection::Down => (
                    to.y - from.bottom(),
                    overlap(from.x, from.right(), to.x, to.right()),
                ),
            };
            if distance < -0.5 || overlap <= 0.0 {
                continue;
            }
            // The nearest first, then the one with the most in common along the edge
            if distance < best_distance - 0.5
                || ((distance - best_distance).abs() <= 0.5 && overlap > best_overlap)
            {
                best = Some(other);
                best_distance = distance;
                best_overlap = overlap;
            }
        }
        best
    }

    /// The tree as text, for a test or a log, `[a|b]` for two side by side and `[a/b]` for one over the
    /// other, leaves by what `name` makes of them.
    #[must_use]
    pub fn describe(&self, name: impl Fn(&T) -> String) -> String {
        fn go<T>(tree: &SplitTree<T>, id: NodeId, name: &dyn Fn(&T) -> String) -> String {
            match tree.node(id).map(|n| &n.kind) {
                Some(Kind::Leaf(content)) => name(content),
                Some(Kind::Split {
                    orientation,
                    first,
                    second,
                }) => format!(
                    "[{}{}{}]",
                    go(tree, *first, name),
                    if *orientation == SplitOrientation::Horizontal {
                        "|"
                    } else {
                        "/"
                    },
                    go(tree, *second, name)
                ),
                None => String::new(),
            }
        }
        self.root
            .map_or_else(String::new, |root| go(self, root, &name))
    }
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    a1.min(b1) - a0.max(b0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &&str) -> String {
        (*s).to_owned()
    }

    #[test]
    fn splitting_and_closing_keep_the_siblings() {
        let mut tree = SplitTree::new();
        let a = tree.add("a").unwrap();
        assert!(tree.add("x").is_none());
        let b = tree
            .split(a, SplitOrientation::Horizontal, "b", false, 0.5)
            .unwrap();
        let c = tree
            .split(b, SplitOrientation::Vertical, "c", false, 0.5)
            .unwrap();
        assert_eq!(tree.describe(name), "[a|[b/c]]");
        assert_eq!(tree.count(), 3);
        let d = tree
            .split(a, SplitOrientation::Vertical, "d", true, 0.5)
            .unwrap();
        assert_eq!(tree.describe(name), "[[d/a]|[b/c]]");
        assert_eq!(tree.remove(b), Some("b"));
        assert_eq!(tree.describe(name), "[[d/a]|c]");
        assert_eq!(tree.remove(c), Some("c"));
        assert_eq!(tree.describe(name), "[d/a]");
        assert_eq!(tree.remove(a), Some("a"));
        assert_eq!(tree.remove(d), Some("d"));
        assert!(tree.is_empty());
        assert_eq!(tree.count(), 0);
        assert_eq!(tree.remove(d), None);
    }

    #[test]
    fn layout_gives_every_leaf_room_and_neighbours_follow_it() {
        let mut tree = SplitTree::new();
        let a = tree.add("a").unwrap();
        let b = tree
            .split(a, SplitOrientation::Horizontal, "b", false, 0.5)
            .unwrap();
        let c = tree
            .split(b, SplitOrientation::Vertical, "c", false, 0.5)
            .unwrap();
        tree.layout(Rect::new(0.0, 0.0, 204.0, 100.0), 4.0, 40.0);
        assert_eq!(tree.bounds(a), Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(tree.bounds(b), Rect::new(104.0, 0.0, 100.0, 48.0));
        assert_eq!(tree.bounds(c), Rect::new(104.0, 52.0, 100.0, 48.0));
        assert_eq!(tree.neighbour(a, SplitDirection::Right), Some(b));
        assert_eq!(tree.neighbour(b, SplitDirection::Down), Some(c));
        assert_eq!(tree.neighbour(c, SplitDirection::Up), Some(b));
        assert_eq!(tree.neighbour(c, SplitDirection::Left), Some(a));
        assert_eq!(tree.neighbour(a, SplitDirection::Left), None);
        let (split, in_first) = tree.edge_owner(a, SplitDirection::Right).unwrap();
        assert!(in_first);
        assert_eq!(tree.orientation(split), Some(SplitOrientation::Horizontal));
        assert!(tree.edge_owner(a, SplitDirection::Left).is_none());
    }

    #[test]
    fn a_pane_keeps_its_least_and_swapping_trades_contents() {
        let mut tree = SplitTree::new();
        let a = tree.add("a").unwrap();
        let b = tree
            .split(a, SplitOrientation::Horizontal, "b", false, 0.0)
            .unwrap();
        let root = tree.root().unwrap();
        tree.layout(Rect::new(0.0, 0.0, 204.0, 10.0), 4.0, 40.0);
        assert_eq!(tree.bounds(a).width, 160.0);
        assert_eq!(tree.bounds(b).width, 40.0);
        tree.set_animating(root, true);
        tree.layout(Rect::new(0.0, 0.0, 204.0, 10.0), 4.0, 40.0);
        assert_eq!(tree.bounds(b).width, 0.0);
        tree.swap(a, b);
        assert_eq!(tree.describe(name), "[b|a]");
        assert_eq!(tree.find_by(|c| *c == "a"), Some(b));
    }
}

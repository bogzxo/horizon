use std::collections::{HashMap, HashSet};

/// Stable key for a tree node. Keys remain valid across visible-list rebuilds and moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TreeNodeId(u64);

impl TreeNodeId {
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeAction {
    pub id: String,
    pub icon: String,
    pub tooltip: String,
}

impl TreeAction {
    #[must_use]
    pub fn new(id: impl Into<String>, icon: impl Into<String>, tooltip: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            tooltip: tooltip.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeNode {
    pub id: TreeNodeId,
    pub text: String,
    pub detail: String,
    pub note: String,
    pub icon: String,
    pub badge: String,
    pub tooltip: String,
    /// Opaque application tag.
    pub tag: Option<String>,
    pub expanded: bool,
    /// True when children may be loaded lazily on expand.
    pub expandable: bool,
    pub bold: bool,
    /// Hint for paint: row should be wrapped by the view when width is known.
    pub wraps: bool,
    /// Hint for paint: detail is key chords.
    pub detail_keys: bool,
    pub actions: Vec<TreeAction>,
    /// Find/filter highlight range in text (byte offsets).
    pub mark: Option<(usize, usize)>,
    /// Additional highlight ranges in text (byte offsets).
    pub lit: Vec<(usize, usize)>,
    pub children: Vec<TreeNodeId>,
    pub parent: Option<TreeNodeId>,
    /// Precomputed visual wrap lines for this node (model/controller helper for paint-driven wrapping).
    pub wrap_lines_cache: Option<Vec<String>>,
}

impl TreeNode {
    #[must_use]
    pub fn new(id: TreeNodeId, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
            detail: String::new(),
            note: String::new(),
            icon: String::new(),
            badge: String::new(),
            tooltip: String::new(),
            tag: None,
            expanded: false,
            expandable: false,
            bold: false,
            wraps: false,
            detail_keys: false,
            actions: Vec::new(),
            mark: None,
            lit: Vec::new(),
            children: Vec::new(),
            parent: None,
            wrap_lines_cache: None,
        }
    }

    #[must_use]
    pub fn has_children(&self) -> bool {
        self.expandable || !self.children.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VisibleRow {
    pub id: TreeNodeId,
    pub depth: usize,
    pub parent: Option<TreeNodeId>,
    /// For wrapped notes: the original node id owns identity/selection; this is a visual line.
    pub owner_id: TreeNodeId,
    pub is_wrap_continuation: bool,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp(usize),
    PageDown(usize),
    Enter,
    Space,
    Escape,
    Backspace,
    Char(char),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeColumn {
    pub title: String,
    pub width: f32,
}

impl TreeColumn {
    #[must_use]
    pub fn new(title: impl Into<String>, width: f32) -> Self {
        Self {
            title: title.into(),
            width,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeEditState {
    pub node: TreeNodeId,
    pub text: String,
    pub selection_start: usize,
    pub selection_end: usize,
    pub problem: Option<String>,
}

impl TreeEditState {
    #[must_use]
    pub fn selection_range(&self) -> (usize, usize) {
        let a = self.selection_start.min(self.text.chars().count());
        let b = self.selection_end.min(self.text.chars().count());
        if a <= b { (a, b) } else { (b, a) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeDropTarget {
    pub parent: TreeNodeId,
    /// Insert before this child; None means append at end.
    pub before: Option<TreeNodeId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeDragState {
    pub nodes: Vec<TreeNodeId>,
    pub over: Option<TreeNodeId>,
    pub target: Option<TreeDropTarget>,
    pub copy: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeKeyOutcome {
    pub consumed: bool,
    pub selection_changed: bool,
    /// Row was "pressed" (selection notification / space press semantics).
    pub pressed: Option<TreeNodeId>,
    pub activated: Option<TreeNodeId>,
    pub toggled: Option<TreeNodeId>,
    pub action_invoked: Option<(TreeNodeId, String)>,
    pub find_changed: bool,
    pub edit_committed: Option<(TreeNodeId, String)>,
    pub edit_cancelled: Option<TreeNodeId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeClickOutcome {
    pub selection_changed: bool,
    pub toggled: Option<TreeNodeId>,
    pub activated: Option<TreeNodeId>,
    pub context_menu: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TreeView {
    nodes: HashMap<TreeNodeId, TreeNode>,
    roots: Vec<TreeNodeId>,
    next_id: u64,
    visible: Vec<VisibleRow>,
    row_heights: Vec<f32>,

    selected: Option<TreeNodeId>,
    anchor: Option<TreeNodeId>,
    also_selected: Vec<TreeNodeId>,
    multi_select: bool,

    type_to_find: bool,
    find_text: String,
    find_missed: bool,

    filter: String,

    columns: Vec<TreeColumn>,
    sort_column: Option<usize>,
    sort_descending: bool,

    edit: Option<TreeEditState>,
    drag: Option<TreeDragState>,

    arrows_press: bool,
    toggle_on_click: bool,

    scroll_offset: f32,
    row_height: f32,
    indent: f32,
}

impl Default for TreeView {
    fn default() -> Self {
        Self::new()
    }
}
impl TreeView {
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            roots: Vec::new(),
            next_id: 1,
            visible: Vec::new(),
            row_heights: Vec::new(),
            selected: None,
            anchor: None,
            also_selected: Vec::new(),
            multi_select: false,
            type_to_find: false,
            find_text: String::new(),
            find_missed: false,
            filter: String::new(),
            columns: Vec::new(),
            sort_column: None,
            sort_descending: false,
            edit: None,
            drag: None,
            arrows_press: true,
            toggle_on_click: true,
            scroll_offset: 0.0,
            row_height: 22.0,
            indent: 16.0,
        }
    }

    // --- node management ---

    pub fn alloc_id(&mut self) -> TreeNodeId {
        let id = TreeNodeId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Inserts a node. If `id` collides, the old node is replaced.
    pub fn insert_node(&mut self, node: TreeNode) {
        self.nodes.insert(node.id, node);
    }

    /// Creates a node, inserts it, and returns its id.
    pub fn create_node(&mut self, text: impl Into<String>) -> TreeNodeId {
        let id = self.alloc_id();
        self.insert_node(TreeNode::new(id, text));
        id
    }

    #[must_use]
    pub fn node(&self, id: TreeNodeId) -> Option<&TreeNode> {
        self.nodes.get(&id)
    }

    pub fn node_mut(&mut self, id: TreeNodeId) -> Option<&mut TreeNode> {
        self.nodes.get_mut(&id)
    }

    #[must_use]
    pub fn roots(&self) -> &[TreeNodeId] {
        &self.roots
    }

    pub fn set_roots(&mut self, roots: Vec<TreeNodeId>) {
        self.roots = roots;
        self.normalize_parent_links();
        self.refresh_visible();
    }

    pub fn add_root(&mut self, id: TreeNodeId) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.parent = None;
        }
        if !self.roots.contains(&id) {
            self.roots.push(id);
        }
        self.refresh_visible();
    }

    /// Adds `child` under `parent`. Safe to call for lazy-loaded children.
    /// Returns false if parent/child missing or move would be invalid.
    pub fn add_child(&mut self, parent: TreeNodeId, child: TreeNodeId) -> bool {
        if parent == child || !self.nodes.contains_key(&parent) || !self.nodes.contains_key(&child)
        {
            return false;
        }
        if self.is_descendant(parent, child) {
            return false; // would create cycle
        }
        self.detach_from_parent_or_roots(child);
        if let Some(child_node) = self.nodes.get_mut(&child) {
            child_node.parent = Some(parent);
        }
        if let Some(parent_node) = self.nodes.get_mut(&parent) {
            if !parent_node.children.contains(&child) {
                parent_node.children.push(child);
            }
        }
        self.refresh_visible();
        true
    }

    pub fn remove_node(&mut self, id: TreeNodeId) -> bool {
        if !self.nodes.contains_key(&id) {
            return false;
        }
        // remove descendants first
        let mut stack = vec![id];
        let mut to_remove = Vec::new();
        while let Some(n) = stack.pop() {
            if let Some(node) = self.nodes.get(&n) {
                stack.extend(node.children.iter().copied());
            }
            to_remove.push(n);
        }
        // detach root/parent links for the top node
        self.detach_from_parent_or_roots(id);
        for n in &to_remove {
            self.nodes.remove(n);
            self.also_selected.retain(|x| x != n);
            if self.selected == Some(*n) {
                self.selected = None;
            }
            if self.anchor == Some(*n) {
                self.anchor = None;
            }
            if let Some(edit) = &self.edit {
                if edit.node == *n {
                    self.edit = None;
                }
            }
            if let Some(drag) = &self.drag {
                if drag.nodes.contains(n) || drag.over == Some(*n) {
                    // cancel drag if it references removed nodes
                }
            }
        }
        if let Some(drag) = &self.drag {
            let invalid = drag.nodes.iter().any(|n| !self.nodes.contains_key(n))
                || drag.over.is_some_and(|n| !self.nodes.contains_key(&n))
                || drag.target.as_ref().is_some_and(|t| {
                    !self.nodes.contains_key(&t.parent)
                        || t.before.is_some_and(|b| !self.nodes.contains_key(&b))
                });
            if invalid {
                self.drag = None;
            }
        }
        self.refresh_visible();
        true
    }

    fn detach_from_parent_or_roots(&mut self, id: TreeNodeId) {
        let parent = self.nodes.get(&id).and_then(|n| n.parent);
        if let Some(parent_id) = parent {
            if let Some(parent_node) = self.nodes.get_mut(&parent_id) {
                parent_node.children.retain(|c| *c != id);
            }
        } else {
            self.roots.retain(|r| *r != id);
        }
        if let Some(node) = self.nodes.get_mut(&id) {
            node.parent = None;
        }
    }

    fn normalize_parent_links(&mut self) {
        // Ensure children point back to parents and roots have no parent.
        let roots = self.roots.clone();
        for r in &roots {
            if let Some(node) = self.nodes.get_mut(r) {
                node.parent = None;
            }
        }
        let ids: Vec<TreeNodeId> = self.nodes.keys().copied().collect();
        for id in ids {
            let children = match self.nodes.get(&id) {
                Some(n) => n.children.clone(),
                None => continue,
            };
            for child in children {
                if let Some(cn) = self.nodes.get_mut(&child) {
                    cn.parent = Some(id);
                }
            }
        }
    }

    #[must_use]
    pub fn is_descendant(&self, node: TreeNodeId, maybe_ancestor: TreeNodeId) -> bool {
        // true if maybe_ancestor is an ancestor of node (i.e. node is in its subtree)
        let mut cur = self.nodes.get(&node).and_then(|n| n.parent);
        while let Some(p) = cur {
            if p == maybe_ancestor {
                return true;
            }
            cur = self.nodes.get(&p).and_then(|n| n.parent);
        }
        false
    }

    #[must_use]
    pub fn is_ancestor(&self, maybe_ancestor: TreeNodeId, node: TreeNodeId) -> bool {
        self.is_descendant(node, maybe_ancestor)
    }
    // --- visibility / flattening ---

    pub fn refresh_visible(&mut self) {
        self.visible.clear();
        self.row_heights.clear();
        let roots = self.roots.clone();
        let filter = self.filter.trim().to_ascii_lowercase();
        let has_filter = !filter.is_empty();

        let mut allowed: Option<HashSet<TreeNodeId>> = None;
        if has_filter {
            let mut set = HashSet::new();
            let ids: Vec<TreeNodeId> = self.nodes.keys().copied().collect();
            for id in ids {
                let matches = self
                    .nodes
                    .get(&id)
                    .is_some_and(|n| node_matches_filter(n, &filter));
                if matches {
                    set.insert(id);
                    // keep ancestors visible
                    let mut cur = self.nodes.get(&id).and_then(|n| n.parent);
                    while let Some(p) = cur {
                        if !set.insert(p) {
                            // ancestor chain already inserted
                        }
                        cur = self.nodes.get(&p).and_then(|n| n.parent);
                    }
                }
            }
            allowed = Some(set);
        }

        let mut stack: Vec<(TreeNodeId, usize)> = Vec::new();
        for root in roots.iter().rev() {
            if self.nodes.contains_key(root) {
                if allowed.as_ref().is_none_or(|s| s.contains(root)) {
                    stack.push((*root, 0));
                }
            }
        }
        // DFS iterative preserving order
        let mut ordered: Vec<(TreeNodeId, usize)> = Vec::new();
        while let Some((id, depth)) = stack.pop() {
            ordered.push((id, depth));
            let (expanded, children) = match self.nodes.get(&id) {
                Some(n) => (n.expanded, n.children.clone()),
                None => continue,
            };
            let show_children = if has_filter {
                // when filtering, auto-expand matching branches
                true
            } else {
                expanded
            };
            if show_children {
                for child in children.iter().rev() {
                    if self.nodes.contains_key(child)
                        && allowed.as_ref().is_none_or(|s| s.contains(child))
                    {
                        stack.push((*child, depth + 1));
                    }
                }
            }
        }

        for (id, depth) in ordered {
            let (parent, text, wraps) = match self.nodes.get(&id) {
                Some(n) => (n.parent, n.text.clone(), n.wraps),
                None => continue,
            };
            if wraps {
                // Model-only: expose wrap as a single row unless precomputed wrap lines exist.
                // Paint layer can provide wrap lines via set_wrap_lines().
                let lines = self
                    .nodes
                    .get(&id)
                    .and_then(|n| n.wrap_lines_cache.clone())
                    .unwrap_or_else(|| vec![text.clone()]);
                for (i, line) in lines.into_iter().enumerate() {
                    self.visible.push(VisibleRow {
                        id,
                        depth,
                        parent,
                        owner_id: id,
                        is_wrap_continuation: i > 0,
                        text: line,
                    });
                }
            } else {
                self.visible.push(VisibleRow {
                    id,
                    depth,
                    parent,
                    owner_id: id,
                    is_wrap_continuation: false,
                    text,
                });
            }
        }

        // Keep selection sane.
        if let Some(sel) = self.selected {
            if !self.nodes.contains_key(&sel) || self.row_index_of(sel).is_none() {
                // If filtered out, keep selected id but it's not visible; C# clears when not visible after refresh.
                // For filtering we keep selection if node exists (can become visible again); if node removed, cleared above.
                if !self.nodes.contains_key(&sel) {
                    self.selected = None;
                } else if has_filter && self.row_index_of(sel).is_none() {
                    self.selected = None;
                }
            }
        }
        let visible_ids: HashSet<TreeNodeId> = self.visible.iter().map(|r| r.id).collect();
        self.also_selected.retain(|id| visible_ids.contains(id));
        if self.selected.is_none() {
            self.also_selected.clear();
        }
        if let Some(a) = self.anchor {
            if self.row_index_of(a).is_none() {
                self.anchor = self.selected;
            }
        }

        if self.row_heights.len() != self.visible.len() {
            self.row_heights
                .resize(self.visible.len(), self.row_height.max(1.0));
        }
        self.clamp_scroll();
    }

    #[must_use]
    pub fn visible_rows(&self) -> &[VisibleRow] {
        &self.visible
    }

    #[must_use]
    pub fn visible_len(&self) -> usize {
        self.visible.len()
    }

    #[must_use]
    pub fn visible_row(&self, index: usize) -> Option<&VisibleRow> {
        self.visible.get(index)
    }

    #[must_use]
    pub fn row_index_of(&self, id: TreeNodeId) -> Option<usize> {
        self.visible
            .iter()
            .position(|r| r.id == id && !r.is_wrap_continuation)
            .or_else(|| self.visible.iter().position(|r| r.id == id))
    }

    /// Virtualization: returns visible row index range for a fixed row height.
    #[must_use]
    pub fn visible_range_fixed(
        &self,
        scroll: f32,
        viewport_height: f32,
        row_height: f32,
    ) -> std::ops::Range<usize> {
        let rh = row_height.max(1.0);
        let total = self.visible.len();
        if total == 0 || viewport_height <= 0.0 {
            return 0..0;
        }
        let scroll = scroll.clamp(0.0, self.max_scroll(viewport_height, rh));
        let first = ((scroll / rh).floor() as usize).min(total);
        let mut last = (((scroll + viewport_height) / rh).ceil() as usize + 1).min(total);
        if last < first {
            last = first;
        }
        first..last
    }

    #[must_use]
    pub fn total_content_height(&self, row_height: f32) -> f32 {
        self.visible.len() as f32 * row_height.max(1.0)
    }

    #[must_use]
    pub fn row_offset(&self, index: usize, row_height: f32) -> f32 {
        index as f32 * row_height.max(1.0)
    }

    #[must_use]
    pub fn row_at_scroll_offset(
        &self,
        y_from_top: f32,
        scroll: f32,
        row_height: f32,
    ) -> Option<usize> {
        let rh = row_height.max(1.0);
        let index = ((y_from_top + scroll) / rh).floor();
        if index < 0.0 {
            return None;
        }
        let idx = index as usize;
        (idx < self.visible.len()).then_some(idx)
    }

    pub fn set_scroll_offset(&mut self, scroll: f32) {
        self.scroll_offset = if scroll.is_finite() {
            scroll.max(0.0)
        } else {
            0.0
        };
    }

    #[must_use]
    pub fn scroll_offset(&self) -> f32 {
        self.scroll_offset
    }

    pub fn clamp_scroll_for_viewport(&mut self, viewport_height: f32, row_height: f32) {
        let max = self.max_scroll(viewport_height, row_height.max(1.0));
        self.scroll_offset = self.scroll_offset.clamp(0.0, max);
    }

    fn clamp_scroll(&mut self) {
        if !self.scroll_offset.is_finite() || self.scroll_offset < 0.0 {
            self.scroll_offset = 0.0;
        }
    }

    fn max_scroll(&self, viewport_height: f32, row_height: f32) -> f32 {
        (self.total_content_height(row_height) - viewport_height.max(0.0)).max(0.0)
    }

    /// Ensures a node is visible (expands ancestors) and returns its visible index.
    pub fn reveal(&mut self, id: TreeNodeId) -> Option<usize> {
        if !self.nodes.contains_key(&id) {
            return None;
        }
        let mut cur = self.nodes.get(&id).and_then(|n| n.parent);
        let mut changed = false;
        while let Some(p) = cur {
            if let Some(node) = self.nodes.get_mut(&p) {
                if !node.expanded {
                    node.expanded = true;
                    changed = true;
                }
                cur = node.parent;
            } else {
                break;
            }
        }
        if changed {
            self.refresh_visible();
        }
        self.row_index_of(id)
    }

    /// Scrolls so the given row is visible. Returns new scroll offset.
    pub fn reveal_in_view(
        &mut self,
        id: TreeNodeId,
        viewport_height: f32,
        row_height: f32,
    ) -> Option<f32> {
        let idx = self.reveal(id)?;
        let rh = row_height.max(1.0);
        let top = self.row_offset(idx, rh);
        let bottom = top + rh;
        let view_top = self.scroll_offset;
        let view_bottom = view_top + viewport_height.max(0.0);
        if top < view_top {
            self.scroll_offset = top;
        } else if bottom > view_bottom {
            self.scroll_offset = (bottom - viewport_height.max(0.0)).max(0.0);
        }
        self.clamp_scroll_for_viewport(viewport_height, rh);
        Some(self.scroll_offset)
    }
    // --- expansion ---

    pub fn set_expanded(&mut self, id: TreeNodeId, expanded: bool) -> bool {
        let Some(node) = self.nodes.get_mut(&id) else {
            return false;
        };
        if !node.has_children() {
            node.expanded = false;
            return false;
        }
        if node.expanded == expanded {
            return false;
        }
        node.expanded = expanded;
        self.refresh_visible();
        true
    }

    pub fn toggle(&mut self, id: TreeNodeId) -> bool {
        let Some(node) = self.nodes.get(&id) else {
            return false;
        };
        if !node.has_children() {
            return false;
        }
        let expanded = !node.expanded;
        self.set_expanded(id, expanded)
    }

    pub fn expand(&mut self, id: TreeNodeId) -> bool {
        self.set_expanded(id, true)
    }

    pub fn collapse(&mut self, id: TreeNodeId) -> bool {
        self.set_expanded(id, false)
    }

    pub fn expand_all(&mut self) {
        for node in self.nodes.values_mut() {
            if node.has_children() {
                node.expanded = true;
            }
        }
        self.refresh_visible();
    }

    pub fn collapse_all(&mut self) {
        for node in self.nodes.values_mut() {
            node.expanded = false;
        }
        self.refresh_visible();
    }

    // --- selection ---

    #[must_use]
    pub fn selected(&self) -> Option<TreeNodeId> {
        self.selected
    }

    #[must_use]
    pub fn selected_items(&self) -> Vec<TreeNodeId> {
        let Some(sel) = self.selected else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(1 + self.also_selected.len());
        out.push(sel);
        for id in &self.also_selected {
            if *id != sel && self.row_index_of(*id).is_some() && !out.contains(id) {
                out.push(*id);
            }
        }
        out
    }

    #[must_use]
    pub fn is_selected(&self, id: TreeNodeId) -> bool {
        self.selected == Some(id) || self.also_selected.iter().any(|x| *x == id)
    }

    pub fn clear_selection(&mut self) {
        self.selected = None;
        self.anchor = None;
        self.also_selected.clear();
    }

    pub fn select(&mut self, id: Option<TreeNodeId>) {
        self.also_selected.clear();
        self.selected = id.filter(|n| self.nodes.contains_key(n));
        self.anchor = self.selected;
        if self.selected.is_none() {
            self.also_selected.clear();
        }
    }

    /// Selects a single row and reveals it.
    pub fn select_and_reveal(&mut self, id: TreeNodeId) -> bool {
        if !self.nodes.contains_key(&id) {
            return false;
        }
        self.reveal(id);
        self.select(Some(id));
        true
    }

    pub fn select_many(&mut self, items: &[TreeNodeId]) {
        self.also_selected.clear();
        let mut it = items
            .iter()
            .copied()
            .filter(|id| self.nodes.contains_key(id));
        self.selected = it.next();
        self.anchor = self.selected;
        for id in it {
            if Some(id) != self.selected && !self.also_selected.contains(&id) {
                self.also_selected.push(id);
            }
        }
    }

    #[must_use]
    pub fn multi_select(&self) -> bool {
        self.multi_select
    }

    pub fn set_multi_select(&mut self, enabled: bool) {
        self.multi_select = enabled;
        if !enabled {
            if let Some(sel) = self.selected {
                self.select(Some(sel));
            } else {
                self.clear_selection();
            }
        }
    }

    /// Handles selection semantics for a click on a visible row.
    pub fn click_select(&mut self, id: TreeNodeId, modifiers: Modifiers) -> bool {
        if !self.nodes.contains_key(&id) {
            return false;
        }
        if !self.multi_select || self.selected.is_none() || (!modifiers.ctrl && !modifiers.shift) {
            let changed = self.selected != Some(id) || !self.also_selected.is_empty();
            self.select(Some(id));
            return changed;
        }

        if modifiers.shift {
            let Some(anchor) = self.anchor.or(self.selected) else {
                self.select(Some(id));
                return true;
            };
            let Some(a) = self.row_index_of(anchor) else {
                self.select(Some(id));
                return true;
            };
            let Some(b) = self.row_index_of(id) else {
                self.select(Some(id));
                return true;
            };
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            self.selected = Some(anchor);
            self.also_selected.clear();
            for row in &self.visible[lo..=hi] {
                if row.is_wrap_continuation {
                    continue;
                }
                if row.id != anchor && !self.also_selected.contains(&row.id) {
                    self.also_selected.push(row.id);
                }
            }
            // Keep anchor stable for shift-range.
            self.anchor = Some(anchor);
            return true;
        }

        // Ctrl toggle
        if self.selected == Some(id) {
            if self.also_selected.is_empty() {
                // keep selection on same row (C# keeps selection when removing only selected)
                return false;
            }
            let next = self.also_selected.remove(0);
            self.selected = Some(next);
            self.anchor = self.selected;
            return true;
        }

        if let Some(pos) = self.also_selected.iter().position(|x| *x == id) {
            self.also_selected.remove(pos);
        } else {
            self.also_selected.push(id);
        }
        self.anchor = self.selected;
        true
    }

    /// Pointer click behavior model. Paint layer decides whether click was on chevron.
    pub fn click_row(
        &mut self,
        id: TreeNodeId,
        modifiers: Modifiers,
        on_chevron: bool,
        is_double_click: bool,
    ) -> TreeClickOutcome {
        let mut out = TreeClickOutcome::default();
        if !self.nodes.contains_key(&id) {
            return out;
        }

        if is_double_click {
            self.select(Some(id));
            out.selection_changed = true;
            out.activated = Some(id);
            return out;
        }

        if on_chevron && self.nodes.get(&id).is_some_and(TreeNode::has_children) {
            let changed = self.selected != Some(id) || !self.also_selected.is_empty();
            self.select(Some(id));
            out.selection_changed = changed;
            if self.toggle(id) {
                out.toggled = Some(id);
            }
            return out;
        }

        let selection_changed = self.click_select(id, modifiers);
        out.selection_changed = selection_changed;

        // C# toggles on click when not multi-select range behavior and toggle_on_click.
        if self.toggle_on_click
            && !modifiers.ctrl
            && !modifiers.shift
            && self.nodes.get(&id).is_some_and(TreeNode::has_children)
        {
            // Match C# drag-pending behavior by exposing toggle here; caller can delay if dragging.
            if self.toggle(id) {
                out.toggled = Some(id);
            }
        }

        out
    }
    // --- keyboard navigation / actions ---

    #[must_use]
    pub fn arrows_press(&self) -> bool {
        self.arrows_press
    }

    pub fn set_arrows_press(&mut self, value: bool) {
        self.arrows_press = value;
    }

    #[must_use]
    pub fn toggle_on_click(&self) -> bool {
        self.toggle_on_click
    }

    pub fn set_toggle_on_click(&mut self, value: bool) {
        self.toggle_on_click = value;
    }

    pub fn handle_key(&mut self, key: TreeKey) -> TreeKeyOutcome {
        let mut out = TreeKeyOutcome::default();

        if let Some(edit) = &self.edit {
            // While editing, keys are owned by the editor; controller exposes edit state.
            // Escape/cancel/commit are handled by commit_edit/cancel_edit.
            let _ = edit;
        }

        match key {
            TreeKey::Escape => {
                if self.drag.is_some() {
                    self.drag = None;
                    out.consumed = true;
                    return out;
                }
                if self.edit.is_some() {
                    let node = self.edit.as_ref().map(|e| e.node);
                    self.edit = None;
                    out.consumed = true;
                    out.edit_cancelled = node;
                    return out;
                }
                if !self.find_text.is_empty() {
                    self.clear_find();
                    out.consumed = true;
                    out.find_changed = true;
                    return out;
                }
                out
            }
            TreeKey::Backspace => {
                if self.type_to_find && !self.find_text.is_empty() {
                    self.find_text.pop();
                    let stay = !self.find_text.is_empty();
                    let from = self.selected.and_then(|id| self.row_index_of(id));
                    if self.find_text.is_empty() {
                        self.find_missed = false;
                    } else {
                        self.find_from(from, stay);
                    }
                    out.consumed = true;
                    out.find_changed = true;
                    out.selection_changed = true;
                }
                out
            }
            TreeKey::Char(c) => {
                if self.type_to_find && !c.is_control() {
                    out.consumed = true;
                    let same_single = self.find_text.chars().count() == 1
                        && self
                            .find_text
                            .chars()
                            .next()
                            .is_some_and(|x| x.eq_ignore_ascii_case(&c));
                    if !same_single {
                        self.find_text.push(c);
                    }
                    let from = self.selected.and_then(|id| self.row_index_of(id));
                    // same single letter again: advance to next match starting with it.
                    // otherwise: stay on current (or find from current) with extended query.
                    self.find_from(from, !same_single);
                    out.find_changed = true;
                    out.selection_changed = true;
                }
                out
            }
            TreeKey::Up => self.move_visible_cursor(-1, false),
            TreeKey::Down => self.move_visible_cursor(1, false),
            TreeKey::Home => self.select_edge_visible(false, false),
            TreeKey::End => self.select_edge_visible(true, false),
            TreeKey::PageUp(rows) => {
                let step = rows.max(1) as isize;
                self.move_visible_cursor(-step, false)
            }
            TreeKey::PageDown(rows) => {
                let step = rows.max(1) as isize;
                self.move_visible_cursor(step, false)
            }
            TreeKey::Left => {
                let Some(sel) = self.selected else {
                    return out;
                };
                let Some(node) = self.nodes.get(&sel).cloned() else {
                    return out;
                };
                if node.expanded && node.has_children() {
                    if self.collapse(sel) {
                        out.toggled = Some(sel);
                    }
                    out.consumed = true;
                } else if let Some(parent) = node.parent {
                    let changed = self.selected != Some(parent) || !self.also_selected.is_empty();
                    self.select(Some(parent));
                    out.consumed = true;
                    out.selection_changed = changed;
                    if self.arrows_press {
                        out.pressed = Some(parent);
                    }
                } else {
                    out.consumed = true;
                }
                out
            }
            TreeKey::Right => {
                let Some(sel) = self.selected else {
                    return out;
                };
                let Some(node) = self.nodes.get(&sel).cloned() else {
                    return out;
                };
                if node.has_children() && !node.expanded {
                    if self.expand(sel) {
                        out.toggled = Some(sel);
                    }
                    out.consumed = true;
                } else if node.expanded {
                    if let Some(first) = node
                        .children
                        .iter()
                        .copied()
                        .find(|c| self.nodes.contains_key(c))
                    {
                        let changed =
                            self.selected != Some(first) || !self.also_selected.is_empty();
                        self.select(Some(first));
                        out.consumed = true;
                        out.selection_changed = changed;
                    } else {
                        out.consumed = true;
                    }
                } else {
                    out.consumed = true;
                }
                out
            }
            TreeKey::Enter => {
                if let Some(sel) = self.selected {
                    out.consumed = true;
                    out.activated = Some(sel);
                }
                out
            }
            TreeKey::Space => {
                if let Some(_sel) = self.selected {
                    if !self.arrows_press {
                        out.consumed = true;
                        out.pressed = Some(_sel);
                        out.activated = None;
                        out.selection_changed = false;
                    }
                }
                out
            }
        }
    }

    /// Selects row `index` in `visible`, optionally extending the multi-select range from `anchor`.
    pub fn select_visible_index(&mut self, index: usize, extend: bool) -> TreeKeyOutcome {
        let mut out = TreeKeyOutcome::default();
        if self.visible.is_empty() {
            return out;
        }
        let target_idx = self.nearest_primary_visible(index.min(self.visible.len() - 1));
        let Some(row_id) = self.visible.get(target_idx).map(|r| r.id) else {
            return out;
        };
        out.consumed = true;
        if extend && self.multi_select {
            let anchor = self.anchor.or(self.selected).unwrap_or(row_id);
            let prev_selected = self.selected;
            let prev_also = self.also_selected.clone();
            let a_idx = self.row_index_of(anchor).unwrap_or(target_idx);
            let (lo, hi) = if a_idx <= target_idx {
                (a_idx, target_idx)
            } else {
                (target_idx, a_idx)
            };
            self.selected = Some(row_id);
            self.anchor = Some(anchor);
            self.also_selected.clear();
            for row in &self.visible[lo..=hi] {
                if row.is_wrap_continuation {
                    continue;
                }
                if row.id != row_id && !self.also_selected.contains(&row.id) {
                    self.also_selected.push(row.id);
                }
            }
            out.selection_changed =
                self.selected != prev_selected || self.also_selected != prev_also;
        } else {
            let changed = self.selected != Some(row_id) || !self.also_selected.is_empty();
            self.select(Some(row_id));
            out.selection_changed = changed;
        }
        if self.arrows_press {
            out.pressed = Some(row_id);
        }
        out
    }

    /// Moves keyboard cursor by `delta` primary visible rows, initializing at first/last if unselected.
    pub fn move_visible_cursor(&mut self, delta: isize, extend: bool) -> TreeKeyOutcome {
        if self.visible.is_empty() {
            return TreeKeyOutcome::default();
        }
        let next = match self.selected.and_then(|id| self.row_index_of(id)) {
            Some(cur) => {
                if delta >= 0 {
                    cur.saturating_add(delta as usize)
                        .min(self.visible.len().saturating_sub(1))
                } else {
                    cur.saturating_sub((-delta) as usize)
                }
            }
            None => {
                if delta < 0 {
                    self.visible.len().saturating_sub(1)
                } else {
                    0
                }
            }
        };
        self.select_visible_index(next, extend)
    }

    /// Selects the first (`to_end == false`) or last (`to_end == true`) primary visible row.
    pub fn select_edge_visible(&mut self, to_end: bool, extend: bool) -> TreeKeyOutcome {
        if self.visible.is_empty() {
            return TreeKeyOutcome::default();
        }
        let idx = if to_end {
            self.visible.len().saturating_sub(1)
        } else {
            0
        };
        self.select_visible_index(idx, extend)
    }

    /// Selects all visible primary rows when multi-select is enabled (Ctrl+A).
    pub fn select_all_visible(&mut self) -> bool {
        if !self.multi_select || self.visible.is_empty() {
            return false;
        }
        let ids: Vec<TreeNodeId> = self
            .visible
            .iter()
            .filter(|r| !r.is_wrap_continuation)
            .map(|r| r.id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        let anchor = self.anchor.or(self.selected).unwrap_or(ids[0]);
        let cursor = self
            .selected
            .filter(|id| ids.contains(id))
            .unwrap_or(ids[0]);
        let prev_selected = self.selected;
        let prev_also = self.also_selected.clone();
        self.selected = Some(cursor);
        self.anchor = Some(anchor);
        self.also_selected = ids.into_iter().filter(|id| *id != cursor).collect();
        self.selected != prev_selected || self.also_selected != prev_also
    }

    fn nearest_primary_visible(&self, idx: usize) -> usize {
        if self
            .visible
            .get(idx)
            .is_some_and(|r| !r.is_wrap_continuation)
        {
            return idx;
        }
        for i in (0..idx).rev() {
            if !self.visible[i].is_wrap_continuation {
                return i;
            }
        }
        idx
    }

    /// Convenience for type-to-find from external text input.
    pub fn type_find_char(&mut self, c: char) -> bool {
        let out = self.handle_key(TreeKey::Char(c));
        out.find_changed
    }

    pub fn type_find_backspace(&mut self) -> bool {
        let out = self.handle_key(TreeKey::Backspace);
        out.find_changed
    }

    fn find_from(&mut self, from: Option<usize>, stay: bool) {
        let query = self.find_text.clone();
        if query.is_empty() || self.visible.is_empty() {
            self.find_missed = false;
            return;
        }
        let start = match from {
            Some(i) => {
                if stay {
                    i
                } else {
                    (i + 1) % self.visible.len()
                }
            }
            None => 0,
        };
        let q = query.to_ascii_lowercase();
        let mut found: Option<usize> = None;
        // pass 1: prefix, pass 2: contains
        for pass in 0..2 {
            for step in 0..self.visible.len() {
                let at = (start + step) % self.visible.len();
                let text = self.visible[at].text.to_ascii_lowercase();
                let is_match = if pass == 0 {
                    text.starts_with(&q)
                } else {
                    text.contains(&q)
                };
                if is_match {
                    found = Some(at);
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        self.find_missed = found.is_none();
        if let Some(at) = found {
            let id = self.visible[at].id;
            self.select(Some(id));
        }
    }
    // --- find / filter ---

    #[must_use]
    pub fn type_to_find(&self) -> bool {
        self.type_to_find
    }

    pub fn set_type_to_find(&mut self, enabled: bool) {
        self.type_to_find = enabled;
        if !enabled {
            self.clear_find();
        }
    }

    #[must_use]
    pub fn find_text(&self) -> &str {
        &self.find_text
    }

    #[must_use]
    pub fn find_missed(&self) -> bool {
        self.find_missed
    }

    pub fn clear_find(&mut self) {
        self.find_text.clear();
        self.find_missed = false;
    }

    /// Filter query (case-insensitive substring). Matching nodes and their ancestors remain visible.
    /// When a filter is active, branches are auto-expanded for visibility.
    pub fn set_filter(&mut self, query: impl Into<String>) {
        self.filter = query.into();
        self.refresh_visible();
    }

    #[must_use]
    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn clear_filter(&mut self) {
        if !self.filter.is_empty() {
            self.filter.clear();
            self.refresh_visible();
        }
    }

    // --- columns ---

    #[must_use]
    pub fn columns(&self) -> &[TreeColumn] {
        &self.columns
    }

    pub fn set_columns(&mut self, columns: Vec<TreeColumn>) {
        self.columns = columns;
    }

    #[must_use]
    pub fn sort_column(&self) -> Option<usize> {
        self.sort_column
    }

    #[must_use]
    pub fn sort_descending(&self) -> bool {
        self.sort_descending
    }

    pub fn set_sort(&mut self, column: Option<usize>, descending: bool) {
        self.sort_column = column;
        self.sort_descending = descending;
    }

    pub fn toggle_sort(&mut self, column: usize) {
        if self.sort_column == Some(column) {
            self.sort_descending = !self.sort_descending;
        } else {
            self.sort_column = Some(column);
            self.sort_descending = false;
        }
    }

    // --- edit ---

    #[must_use]
    pub fn edit_state(&self) -> Option<&TreeEditState> {
        self.edit.as_ref()
    }

    pub fn edit_state_mut(&mut self) -> Option<&mut TreeEditState> {
        self.edit.as_mut()
    }

    pub fn begin_edit(
        &mut self,
        node: TreeNodeId,
        text: impl Into<String>,
        selection_start: usize,
        selection_end: usize,
    ) -> bool {
        if !self.nodes.contains_key(&node) {
            return false;
        }
        self.reveal(node);
        self.select(Some(node));
        self.edit = Some(TreeEditState {
            node,
            text: text.into(),
            selection_start,
            selection_end,
            problem: None,
        });
        true
    }

    pub fn set_edit_text(&mut self, text: impl Into<String>) {
        if let Some(edit) = &mut self.edit {
            edit.text = text.into();
        }
    }

    pub fn set_edit_problem(&mut self, problem: Option<String>) {
        if let Some(edit) = &mut self.edit {
            edit.problem = problem.filter(|p| !p.is_empty());
        }
    }

    /// Commits edit. Caller is responsible for validation; this only clears state and returns payload.
    /// The node text is not mutated automatically (owner may want to validate/apply differently).
    pub fn commit_edit(&mut self) -> Option<(TreeNodeId, String)> {
        let edit = self.edit.take()?;
        Some((edit.node, edit.text))
    }

    pub fn cancel_edit(&mut self) -> Option<TreeNodeId> {
        let edit = self.edit.take()?;
        Some(edit.node)
    }

    // --- drag / move ---

    #[must_use]
    pub fn drag_state(&self) -> Option<&TreeDragState> {
        self.drag.as_ref()
    }

    pub fn begin_drag(&mut self, nodes: Vec<TreeNodeId>, copy: bool) -> bool {
        let nodes: Vec<TreeNodeId> = nodes
            .into_iter()
            .filter(|id| self.nodes.contains_key(id))
            .collect();
        if nodes.is_empty() {
            return false;
        }
        self.drag = Some(TreeDragState {
            nodes,
            over: None,
            target: None,
            copy,
        });
        true
    }

    pub fn update_drag_target(&mut self, over: Option<TreeNodeId>, target: Option<TreeDropTarget>) {
        let Some(drag_nodes) = self.drag.as_ref().map(|d| d.nodes.clone()) else {
            return;
        };
        let over = over.filter(|id| self.nodes.contains_key(id));
        let target = target.filter(|t| self.can_drop(&drag_nodes, t));
        if let Some(drag) = &mut self.drag {
            drag.over = over;
            drag.target = target;
        }
    }

    pub fn set_drag_copy(&mut self, copy: bool) {
        if let Some(drag) = &mut self.drag {
            drag.copy = copy;
        }
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
    }

    /// Validates drop target. Prevents cycles, missing nodes, and no-op moves.
    #[must_use]
    pub fn can_drop(&self, moving: &[TreeNodeId], target: &TreeDropTarget) -> bool {
        if moving.is_empty() {
            return false;
        }
        if !self.nodes.contains_key(&target.parent) {
            return false;
        }
        if let Some(before) = target.before {
            if !self.nodes.contains_key(&before) {
                return false;
            }
            // before must be a child of target.parent
            let Some(parent) = self.nodes.get(&target.parent) else {
                return false;
            };
            if !parent.children.contains(&before) {
                return false;
            }
            if moving.contains(&before) {
                return false;
            }
        }
        for &m in moving {
            if !self.nodes.contains_key(&m) {
                return false;
            }
            if m == target.parent {
                return false;
            }
            // cannot drop a node into its own descendant
            if self.is_descendant(target.parent, m) {
                return false;
            }
        }

        // No-op: all moving nodes already in same parent and positions unchanged.
        if moving
            .iter()
            .all(|m| self.nodes.get(m).and_then(|n| n.parent) == Some(target.parent))
        {
            let Some(parent) = self.nodes.get(&target.parent) else {
                return false;
            };
            let mut simulated: Vec<TreeNodeId> = parent
                .children
                .iter()
                .copied()
                .filter(|id| !moving.contains(id))
                .collect();
            let insert_at = match target.before {
                Some(before) => simulated
                    .iter()
                    .position(|x| *x == before)
                    .unwrap_or(simulated.len()),
                None => simulated.len(),
            };
            let mut with_insert = simulated.clone();
            for (i, id) in moving.iter().copied().enumerate() {
                with_insert.insert(insert_at + i, id);
            }
            // Compare against original order
            if with_insert == parent.children {
                return false;
            }
            // Also detect equivalent "before first moved" no-op.
            let _ = &mut simulated;
        }

        true
    }

    /// Moves nodes to target. Returns true when tree changed.
    /// Moving is applied in the order provided. Nodes already under target keep relative order.
    pub fn move_nodes(&mut self, moving: &[TreeNodeId], target: TreeDropTarget) -> bool {
        if !self.can_drop(moving, &target) {
            return false;
        }
        // Detach all moving nodes first.
        let mut unique: Vec<TreeNodeId> = Vec::new();
        for id in moving {
            if !unique.contains(id) {
                unique.push(*id);
            }
        }
        for id in &unique {
            self.detach_from_parent_or_roots(*id);
        }
        let Some(parent) = self.nodes.get_mut(&target.parent) else {
            return false;
        };
        let insert_at = match target.before {
            Some(before) => parent
                .children
                .iter()
                .position(|x| *x == before)
                .unwrap_or(parent.children.len()),
            None => parent.children.len(),
        };
        for (i, id) in unique.iter().copied().enumerate() {
            parent.children.insert(insert_at + i, id);
        }
        for id in unique {
            if let Some(node) = self.nodes.get_mut(&id) {
                node.parent = Some(target.parent);
            }
        }
        self.refresh_visible();
        true
    }

    /// Completes drag using current target. Returns moved nodes and target.
    pub fn complete_drag(&mut self) -> Option<(Vec<TreeNodeId>, TreeDropTarget, bool)> {
        let drag = self.drag.clone()?;
        let target = drag.target.clone()?;
        if !self.can_drop(&drag.nodes, &target) {
            self.drag = None;
            return None;
        }
        let copy = drag.copy;
        let moved = drag.nodes.clone();
        let ok = if copy {
            self.copy_nodes(&moved, target.clone())
        } else {
            self.move_nodes(&moved, target.clone())
        };
        self.drag = None;
        if ok {
            Some((moved, target, copy))
        } else {
            None
        }
    }

    /// Copies nodes (with subtree) under target. New ids are generated; selection unchanged.
    pub fn copy_nodes(&mut self, sources: &[TreeNodeId], target: TreeDropTarget) -> bool {
        if sources.is_empty() || !self.nodes.contains_key(&target.parent) {
            return false;
        }
        if let Some(before) = target.before {
            let Some(parent) = self.nodes.get(&target.parent) else {
                return false;
            };
            if !parent.children.contains(&before) || sources.contains(&before) {
                return false;
            }
        }
        for &m in sources {
            if !self.nodes.contains_key(&m)
                || m == target.parent
                || self.is_descendant(target.parent, m)
            {
                return false;
            }
        }
        let mut created: Vec<TreeNodeId> = Vec::new();
        for &src in sources {
            if let Some(id) = self.clone_recursive(src, Some(target.parent)) {
                created.push(id);
            }
        }
        if created.is_empty() {
            return false;
        }
        let Some(parent) = self.nodes.get_mut(&target.parent) else {
            return false;
        };
        let insert_at = match target.before {
            Some(before) => parent
                .children
                .iter()
                .position(|x| *x == before)
                .unwrap_or(parent.children.len()),
            None => parent.children.len(),
        };
        for (i, id) in created.iter().copied().enumerate() {
            parent.children.insert(insert_at + i, id);
        }
        self.refresh_visible();
        true
    }

    fn clone_recursive(
        &mut self,
        src: TreeNodeId,
        parent: Option<TreeNodeId>,
    ) -> Option<TreeNodeId> {
        let src_node = self.nodes.get(&src)?.clone();
        let new_id = self.alloc_id();
        let mut new_node = src_node.clone();
        new_node.id = new_id;
        new_node.parent = parent;
        new_node.children.clear();
        new_node.wrap_lines_cache = src_node.wrap_lines_cache.clone();
        self.nodes.insert(new_id, new_node);
        let children = src_node.children.clone();
        for child in children {
            if let Some(child_new) = self.clone_recursive(child, Some(new_id)) {
                if let Some(parent_node) = self.nodes.get_mut(&new_id) {
                    parent_node.children.push(child_new);
                }
            }
        }
        Some(new_id)
    }

    // --- options / metadata ---

    #[must_use]
    pub fn row_height(&self) -> f32 {
        self.row_height
    }

    pub fn set_row_height(&mut self, value: f32) {
        self.row_height = if value.is_finite() && value > 0.0 {
            value
        } else {
            22.0
        };
    }

    #[must_use]
    pub fn indent(&self) -> f32 {
        self.indent
    }

    pub fn set_indent(&mut self, value: f32) {
        self.indent = if value.is_finite() && value >= 0.0 {
            value
        } else {
            16.0
        };
    }

    /// Sets precomputed wrap lines for a wrapped node (visual lines). First line is the node's first line.
    /// Pass empty vec to clear.
    pub fn set_wrap_lines(&mut self, id: TreeNodeId, lines: Vec<String>) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.wrap_lines_cache = if lines.is_empty() { None } else { Some(lines) };
        }
    }

    #[must_use]
    pub fn visible_row_heights(&self) -> &[f32] {
        &self.row_heights
    }

    pub fn set_visible_row_heights(&mut self, heights: Vec<f32>) {
        self.row_heights = heights;
        if self.row_heights.len() != self.visible.len() {
            self.row_heights
                .resize(self.visible.len(), self.row_height.max(1.0));
        }
        self.clamp_scroll();
    }

    /// Rebuild visible rows and compute per-row heights (supports variable-height wrapping/rows).
    pub fn refresh_visible_with_row_heights<F>(&mut self, mut measure: F)
    where
        F: FnMut(&VisibleRow, &TreeNode) -> f32,
    {
        self.refresh_visible();
        self.row_heights.clear();
        self.row_heights.reserve(self.visible.len());
        for row in &self.visible {
            let h = self
                .nodes
                .get(&row.id)
                .map(|n| measure(row, n))
                .unwrap_or(self.row_height)
                .max(1.0);
            self.row_heights.push(h);
        }
    }

    #[must_use]
    pub fn total_content_height_variable(&self) -> f32 {
        if self.row_heights.len() == self.visible.len() {
            self.row_heights.iter().sum()
        } else {
            self.total_content_height(self.row_height)
        }
    }

    #[must_use]
    pub fn row_offset_variable(&self, index: usize) -> f32 {
        if self.row_heights.len() != self.visible.len() {
            return self.row_offset(index, self.row_height);
        }
        self.row_heights.iter().take(index).sum()
    }

    #[must_use]
    pub fn visible_range_variable(
        &self,
        scroll: f32,
        viewport_height: f32,
    ) -> std::ops::Range<usize> {
        let total = self.visible.len();
        if total == 0 || viewport_height <= 0.0 {
            return 0..0;
        }
        if self.row_heights.len() != total {
            return self.visible_range_fixed(scroll, viewport_height, self.row_height);
        }
        let max_scroll = (self.total_content_height_variable() - viewport_height.max(0.0)).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let bottom = scroll + viewport_height;
        let mut y = 0.0f32;
        let mut start = total;
        let mut end = total;
        for (i, h) in self.row_heights.iter().copied().enumerate() {
            let y2 = y + h.max(1.0);
            if start == total && y2 > scroll {
                start = i;
            }
            if y < bottom {
                end = i + 1;
            } else if start != total {
                break;
            }
            y = y2;
        }
        if start == total {
            0..0
        } else {
            start..end.min(total)
        }
    }

    pub fn reveal_in_view_variable(&mut self, id: TreeNodeId, viewport_height: f32) -> Option<f32> {
        let idx = self.reveal(id)?;
        if self.row_heights.len() != self.visible.len() {
            return self.reveal_in_view(id, viewport_height, self.row_height);
        }
        let top = self.row_offset_variable(idx);
        let h = *self
            .row_heights
            .get(idx)
            .unwrap_or(&self.row_height.max(1.0));
        let bottom = top + h;
        let view_top = self.scroll_offset;
        let view_bottom = view_top + viewport_height.max(0.0);
        if top < view_top {
            self.scroll_offset = top;
        } else if bottom > view_bottom {
            self.scroll_offset = (bottom - viewport_height.max(0.0)).max(0.0);
        }
        let max = (self.total_content_height_variable() - viewport_height.max(0.0)).max(0.0);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max);
        Some(self.scroll_offset)
    }
}

fn node_matches_filter(node: &TreeNode, filter_lower: &str) -> bool {
    if filter_lower.is_empty() {
        return true;
    }
    node.text.to_ascii_lowercase().contains(filter_lower)
        || node.detail.to_ascii_lowercase().contains(filter_lower)
        || node.note.to_ascii_lowercase().contains(filter_lower)
        || node.badge.to_ascii_lowercase().contains(filter_lower)
        || node
            .tag
            .as_deref()
            .is_some_and(|t| t.to_ascii_lowercase().contains(filter_lower))
}

impl TreeView {
    #[must_use]
    pub fn parent_of(&self, id: TreeNodeId) -> Option<TreeNodeId> {
        self.nodes.get(&id).and_then(|n| n.parent)
    }

    #[must_use]
    pub fn children_of(&self, id: TreeNodeId) -> Option<&[TreeNodeId]> {
        self.nodes.get(&id).map(|n| n.children.as_slice())
    }

    #[must_use]
    pub fn depth_of(&self, id: TreeNodeId) -> Option<usize> {
        if !self.nodes.contains_key(&id) {
            return None;
        }
        let mut depth = 0usize;
        let mut cur = self.nodes.get(&id).and_then(|n| n.parent);
        while let Some(p) = cur {
            depth += 1;
            cur = self.nodes.get(&p).and_then(|n| n.parent);
        }
        Some(depth)
    }

    #[must_use]
    pub fn ancestors(&self, id: TreeNodeId) -> Vec<TreeNodeId> {
        let mut out = Vec::new();
        let mut cur = self.nodes.get(&id).and_then(|n| n.parent);
        while let Some(p) = cur {
            out.push(p);
            cur = self.nodes.get(&p).and_then(|n| n.parent);
        }
        out
    }

    /// Moves selection to first visible row if nothing is selected.
    pub fn ensure_selection(&mut self) {
        if self.selected.is_some() {
            return;
        }
        if let Some(first) = self.visible.first() {
            self.selected = Some(first.id);
            self.anchor = self.selected;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tree() -> (
        TreeView,
        TreeNodeId,
        TreeNodeId,
        TreeNodeId,
        TreeNodeId,
        TreeNodeId,
    ) {
        let mut tv = TreeView::new();
        let root = tv.create_node("root");
        let a = tv.create_node("alpha");
        let b = tv.create_node("beta");
        let a1 = tv.create_node("alpha-1");
        let a2 = tv.create_node("alpha-2");
        tv.add_root(root);
        tv.add_child(root, a);
        tv.add_child(root, b);
        tv.add_child(a, a1);
        tv.add_child(a, a2);
        tv.set_expanded(root, true);
        tv.refresh_visible();
        (tv, root, a, b, a1, a2)
    }

    #[test]
    fn stable_ids_and_hierarchy() {
        let (mut tv, root, a, b, a1, a2) = sample_tree();
        assert_eq!(tv.roots(), &[root]);
        assert_eq!(tv.children_of(root), Some([a, b].as_slice()));
        assert_eq!(tv.children_of(a), Some([a1, a2].as_slice()));
        assert_eq!(tv.parent_of(a1), Some(a));
        assert_eq!(tv.depth_of(a2), Some(2));
        // ids remain stable after refresh
        tv.refresh_visible();
        assert_eq!(tv.node(a).unwrap().text, "alpha");
        assert_eq!(tv.node(a2).unwrap().id, a2);
    }

    #[test]
    fn open_state_and_visible_rows() {
        let (mut tv, root, a, _b, a1, a2) = sample_tree();
        let ids: Vec<_> = tv.visible_rows().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![root, a, _b]); // collapsed
        assert!(tv.expand(a));
        let ids: Vec<_> = tv.visible_rows().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![root, a, a1, a2, _b]);
        assert!(tv.collapse(a));
        let ids: Vec<_> = tv.visible_rows().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![root, a, _b]);
    }

    #[test]
    fn virtualization_range_fixed() {
        let mut tv = TreeView::new();
        let mut ids = Vec::new();
        for i in 0..100 {
            let id = tv.create_node(format!("row {i}"));
            ids.push(id);
            tv.add_root(id);
        }
        tv.refresh_visible();
        assert_eq!(tv.total_content_height(20.0), 2000.0);
        let range = tv.visible_range_fixed(100.0, 60.0, 20.0);
        assert_eq!(range, 5..9); // 100/20=5 start, (160/20)=8 ceil +1 => 9
        assert_eq!(tv.row_at_scroll_offset(10.0, 100.0, 20.0), Some(5));
        assert_eq!(tv.visible_row(5).unwrap().id, ids[5]);
    }

    #[test]
    fn selection_single_and_range() {
        let (mut tv, root, a, b, a1, a2) = sample_tree();
        tv.expand(a);
        tv.set_multi_select(true);
        tv.select(Some(root));
        let changed = tv.click_select(
            a2,
            Modifiers {
                shift: true,
                ctrl: false,
                alt: false,
            },
        );
        assert!(changed);
        let sel = tv.selected_items();
        assert_eq!(sel, vec![root, a, a1, a2]);
        // ctrl toggle removes one
        let _ = tv.click_select(
            a1,
            Modifiers {
                ctrl: true,
                shift: false,
                alt: false,
            },
        );
        let sel = tv.selected_items();
        assert_eq!(sel, vec![root, a, a2]);
        // click without modifiers collapses to single
        let _ = tv.click_select(b, Modifiers::default());
        assert_eq!(tv.selected_items(), vec![b]);
    }

    #[test]
    fn keyboard_navigation_and_toggle() {
        let (mut tv, root, a, b, a1, _a2) = sample_tree();
        tv.select(Some(root));
        let out = tv.handle_key(TreeKey::Down);
        assert!(out.selection_changed);
        assert_eq!(tv.selected(), Some(a));
        let out = tv.handle_key(TreeKey::Right); // expand
        assert_eq!(out.toggled, Some(a));
        assert!(tv.node(a).unwrap().expanded);
        let _out = tv.handle_key(TreeKey::Right); // into first child
        assert_eq!(tv.selected(), Some(a1));
        let out = tv.handle_key(TreeKey::Left); // to parent
        assert_eq!(tv.selected(), Some(a));
        assert!(out.selection_changed);
        let out = tv.handle_key(TreeKey::Left); // collapse
        assert_eq!(out.toggled, Some(a));
        assert!(!tv.node(a).unwrap().expanded);
        let _ = tv.handle_key(TreeKey::Down);
        assert_eq!(tv.selected(), Some(b));
    }

    #[test]
    fn find_type_to_and_filter() {
        let (mut tv, _root, a, b, a1, a2) = sample_tree();
        tv.expand(a);
        tv.set_type_to_find(true);
        tv.select(Some(_root));
        assert!(tv.type_find_char('b'));
        assert_eq!(tv.selected(), Some(b));
        assert_eq!(tv.find_text(), "b");
        assert!(!tv.find_missed());
        assert!(tv.type_find_char('z')); // "bz" no match
        assert!(tv.find_missed());
        let out = tv.handle_key(TreeKey::Escape);
        assert!(out.find_changed);
        assert_eq!(tv.find_text(), "");

        // filter keeps ancestors of matches
        tv.set_filter("alpha-2");
        let ids: Vec<_> = tv.visible_rows().iter().map(|r| r.id).collect();
        assert_eq!(ids, vec![_root, a, a2]);
        tv.clear_filter();
        let ids: Vec<_> = tv.visible_rows().iter().map(|r| r.id).collect();
        // collapsed again (expand state preserved on nodes; a was expanded before filter)
        assert_eq!(ids, vec![_root, a, a1, a2, b]);
    }

    #[test]
    fn edit_state_lifecycle() {
        let (mut tv, _root, a, _b, _a1, _a2) = sample_tree();
        assert!(tv.begin_edit(a, "alpha", 0, 5));
        assert_eq!(tv.edit_state().unwrap().node, a);
        tv.set_edit_text("renamed");
        tv.set_edit_problem(Some("bad".into()));
        assert_eq!(tv.edit_state().unwrap().problem.as_deref(), Some("bad"));
        tv.set_edit_problem(None);
        let committed = tv.commit_edit().unwrap();
        assert_eq!(committed, (a, "renamed".to_string()));
        assert!(tv.edit_state().is_none());
        assert!(tv.begin_edit(a, "x", 0, 1));
        assert_eq!(tv.cancel_edit(), Some(a));
    }

    #[test]
    fn moving_rows_safely() {
        let (mut tv, root, a, b, a1, a2) = sample_tree();
        // cannot move node into its own descendant
        let bad = TreeDropTarget {
            parent: a1,
            before: None,
        };
        assert!(!tv.can_drop(&[a], &bad));
        assert!(!tv.move_nodes(&[a], bad));

        // move a1 after b under root
        let target = TreeDropTarget {
            parent: root,
            before: None,
        };
        assert!(tv.can_drop(&[a1], &target));
        assert!(tv.move_nodes(&[a1], target));
        assert_eq!(tv.children_of(a), Some([a2].as_slice()));
        assert_eq!(tv.children_of(root), Some([a, b, a1].as_slice()));
        assert_eq!(tv.parent_of(a1), Some(root));

        // no-op move rejected
        let noop = TreeDropTarget {
            parent: root,
            before: Some(b),
        };
        assert!(!tv.can_drop(&[b], &noop));
    }

    #[test]
    fn columns_and_sort_state() {
        let mut tv = TreeView::new();
        tv.set_columns(vec![
            TreeColumn::new("Name", 200.0),
            TreeColumn::new("Kind", 100.0),
        ]);
        assert_eq!(tv.columns().len(), 2);
        assert_eq!(tv.sort_column(), None);
        tv.toggle_sort(0);
        assert_eq!(tv.sort_column(), Some(0));
        assert!(!tv.sort_descending());
        tv.toggle_sort(0);
        assert!(tv.sort_descending());
        tv.toggle_sort(1);
        assert_eq!(tv.sort_column(), Some(1));
        assert!(!tv.sort_descending());
    }
}

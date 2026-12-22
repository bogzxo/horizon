#![warn(missing_docs)]
//! Dock layout state, arrangement, drag/drop resolution, and persistence for Horizon UI.
//!
//! This crate ports the core behavior of Horizon.UI docking: split/tab trees,
//! floating windows, visibility with remembered placement, layout arrangement,
//! hit testing, and JSON layout persistence. It is pure CPU/UI logic with no
//! rendering dependencies.

use std::collections::{BTreeMap, HashMap, HashSet};

use glam::Vec2;
use horizon_core::Rect;
use serde::{Deserialize, Serialize};

const WORKSPACE_EDGE_MARGIN: f32 = 16.0;
const EDGE_FRACTION: f32 = 0.25;
const CENTER_MIN_SIZE: Vec2 = Vec2::new(120.0, 80.0);

fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.05, 0.95)
    } else {
        0.24
    }
}

/// Edge or presentation mode where a dock pane sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockSide {
    /// Left dock edge.
    Left,
    /// Right dock edge.
    Right,
    /// Top dock edge.
    Top,
    /// Bottom dock edge.
    Bottom,
    /// Tabbed into a group.
    Center,
    /// Detached floating window.
    Float,
}

impl Default for DockSide {
    fn default() -> Self {
        Self::Left
    }
}

/// Axis along which a split divides its bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockSplitOrientation {
    /// First is left, second is right.
    Horizontal,
    /// First is top, second is bottom.
    Vertical,
}

/// Resolved drop zone while dragging a pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DockDropZone {
    /// Split target group on the left.
    Left,
    /// Split target group on the right.
    Right,
    /// Split target group on the top.
    Top,
    /// Split target group on the bottom.
    Bottom,
    /// Tab into target group.
    Tab,
    /// Dock at workspace left edge.
    WorkspaceLeft,
    /// Dock at workspace right edge.
    WorkspaceRight,
    /// Dock at workspace top edge.
    WorkspaceTop,
    /// Dock at workspace bottom edge.
    WorkspaceBottom,
    /// Float at pointer.
    Float,
    /// Move to an external zone.
    ExternalZone,
}

/// Resolved drop target.
#[derive(Clone, Debug, PartialEq)]
pub struct DockDropTarget {
    /// Target pane id for local group drops.
    pub target_pane_id: Option<String>,
    /// Resolved zone.
    pub zone: DockDropZone,
    /// Preview rectangle in workspace coordinates.
    pub preview_rect: Rect,
    /// External zone id for external drops.
    pub external_zone_id: Option<String>,
    /// Optional human-readable label for external zone drop previews.
    pub external_label: Option<String>,
}

impl DockDropTarget {
    fn new(target_pane_id: Option<String>, zone: DockDropZone, preview_rect: Rect) -> Self {
        Self {
            target_pane_id,
            zone,
            preview_rect,
            external_zone_id: None,
            external_label: None,
        }
    }
    /// Creates an external-zone drop target.
    pub fn external(zone_id: String, preview_rect: Rect) -> Self {
        Self {
            target_pane_id: None,
            zone: DockDropZone::ExternalZone,
            preview_rect,
            external_zone_id: Some(zone_id),
            external_label: None,
        }
    }
    /// Creates an external-zone drop target carrying a preview label.
    pub fn external_with_label(
        zone_id: String,
        label: Option<String>,
        preview_rect: Rect,
    ) -> Self {
        Self {
            target_pane_id: None,
            zone: DockDropZone::ExternalZone,
            preview_rect,
            external_zone_id: Some(zone_id),
            external_label: label,
        }
    }
}

/// Shell-attached external dock zone descriptor (C# `DockZoneHost` geometry & label metadata).
#[derive(Clone, Debug, PartialEq)]
pub struct DockExternalZone {
    /// Stable unique identifier persisted in [`DockLayoutState::external_zones`].
    pub zone_id: String,
    /// Human-readable label shown on the drag-to-dock preview badge.
    pub label: String,
    /// Side indicator controlling the drop preview half-rect (or full rect for `Center`/`Float`).
    pub preview_side: DockSide,
    /// Drop-target bounds in workspace/module coordinates (Y-down).
    pub bounds: Rect,
}

impl DockExternalZone {
    /// Creates an external zone descriptor, defaulting an empty label to `zone_id`.
    pub fn new(
        zone_id: impl Into<String>,
        label: impl Into<String>,
        preview_side: DockSide,
        bounds: Rect,
    ) -> Self {
        let zone_id = zone_id.into();
        let label = label.into();
        let label = if label.trim().is_empty() {
            zone_id.clone()
        } else {
            label
        };
        Self {
            zone_id,
            label,
            preview_side,
            bounds,
        }
    }
}

/// Metadata for a dockable pane.
#[derive(Clone, Debug, PartialEq)]
pub struct DockPane {
    /// Stable unique id.
    pub id: String,
    /// Minimum content size.
    pub min_size: Vec2,
    /// Default side when first placed.
    pub default_side: DockSide,
    /// Default split ratio when first docked.
    pub default_ratio: f32,
    /// Initial floating size.
    pub default_float_size: Vec2,
    /// Whether the pane can be closed/hidden.
    pub closable: bool,
    /// Whether the pane can float.
    pub can_float: bool,
    /// Whether the pane can dock.
    pub can_dock: bool,
    /// Initial visibility when no saved state exists.
    pub default_visible: bool,
}

impl DockPane {
    /// Creates a pane with common defaults.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            min_size: Vec2::new(140.0, 90.0),
            default_side: DockSide::Left,
            default_ratio: 0.22,
            default_float_size: Vec2::new(340.0, 260.0),
            closable: true,
            can_float: true,
            can_dock: true,
            default_visible: true,
        }
    }
}

/// A node in the persisted dock layout tree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum DockLayoutNode {
    /// Binary split.
    #[serde(rename = "split")]
    Split(DockSplitNode),
    /// Tab group / center slot.
    #[serde(rename = "tabs")]
    Tabs(DockTabGroupNode),
}

impl DockLayoutNode {
    /// Deep clone (explicit name for parity with C#).
    pub fn deep_clone(&self) -> Self {
        self.clone()
    }
}

/// Split node dividing space between first and second children.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockSplitNode {
    /// Split orientation.
    pub orientation: DockSplitOrientation,
    /// Ratio assigned to first child.
    pub ratio: f32,
    /// First child (left/top).
    pub first: Box<DockLayoutNode>,
    /// Second child (right/bottom).
    pub second: Box<DockLayoutNode>,
}

/// Leaf group containing tabbed pane ids.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockTabGroupNode {
    /// Pane ids in tab order.
    #[serde(default)]
    pub pane_ids: Vec<String>,
    /// Active pane id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_pane_id: Option<String>,
    /// Whether this is the center slot.
    #[serde(default)]
    pub is_center_slot: bool,
}

impl DockTabGroupNode {
    fn new_tabs(pane_id: String) -> Self {
        Self {
            pane_ids: vec![pane_id.clone()],
            active_pane_id: Some(pane_id),
            is_center_slot: false,
        }
    }
    fn center_slot() -> Self {
        Self {
            pane_ids: Vec::new(),
            active_pane_id: None,
            is_center_slot: true,
        }
    }
}

/// Saved floating rectangle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockFloatingState {
    /// Pane id.
    pub pane_id: String,
    /// X offset relative to workspace content min.
    pub x: f32,
    /// Y offset relative to workspace content min.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl DockFloatingState {
    fn deep_clone(&self) -> Self {
        self.clone()
    }
}

/// Remembered placement for hidden/detached panes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockSavedPlacement {
    /// Side/mode.
    #[serde(default)]
    pub side: DockSide,
    /// Anchor pane id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_pane_id: Option<String>,
    /// Anchor subtree pane ids for LCA restore.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_subtree_pane_ids: Option<Vec<String>>,
    /// Tab ids in previous group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_group_pane_ids: Option<Vec<String>>,
    /// Tab index in previous group.
    #[serde(default = "default_tab_index")]
    pub tab_index: i32,
    /// Whether anchor target was the center slot.
    #[serde(default)]
    pub anchor_target_is_center: bool,
    /// Split ratio.
    #[serde(default = "default_ratio")]
    pub ratio: f32,
    /// Floating bounds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floating_bounds: Option<DockFloatingState>,
    /// External zone id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_zone_id: Option<String>,
}

fn default_tab_index() -> i32 {
    -1
}
fn default_ratio() -> f32 {
    0.22
}

impl Default for DockSavedPlacement {
    fn default() -> Self {
        Self {
            side: DockSide::Left,
            anchor_pane_id: None,
            anchor_subtree_pane_ids: None,
            tab_group_pane_ids: None,
            tab_index: -1,
            anchor_target_is_center: false,
            ratio: 0.22,
            floating_bounds: None,
            external_zone_id: None,
        }
    }
}

impl DockSavedPlacement {
    fn deep_clone(&self) -> Self {
        self.clone()
    }
}

/// Complete serializable workspace layout state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DockLayoutState {
    /// Schema version.
    #[serde(default = "default_version")]
    pub version: i32,
    /// Root node.
    #[serde(default)]
    pub root: Option<DockLayoutNode>,
    /// Floating panes in back-to-front order.
    #[serde(default)]
    pub floating: Vec<DockFloatingState>,
    /// Visibility per pane id.
    #[serde(default)]
    pub visibility: BTreeMap<String, bool>,
    /// External zone per pane id.
    #[serde(default)]
    pub external_zones: BTreeMap<String, String>,
    /// Remembered placements per pane id.
    #[serde(default)]
    pub remembered_placements: BTreeMap<String, DockSavedPlacement>,
}
fn default_version() -> i32 {
    1
}

impl Default for DockLayoutState {
    fn default() -> Self {
        Self {
            version: 1,
            root: None,
            floating: Vec::new(),
            visibility: BTreeMap::new(),
            external_zones: BTreeMap::new(),
            remembered_placements: BTreeMap::new(),
        }
    }
}

impl DockLayoutState {
    /// Current schema version.
    pub const CURRENT_VERSION: i32 = 1;

    /// Deep clone.
    pub fn deep_clone(&self) -> Self {
        self.clone()
    }

    /// Serializes to JSON.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }

    /// Serializes to pretty JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parses JSON.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Result of hit testing the arranged workspace.
#[derive(Clone, Debug, PartialEq)]
pub enum DockHit {
    /// No hit.
    None,
    /// Hit a splitter.
    Splitter {
        /// Index in arranged splitters.
        index: usize,
    },
    /// Hit a docked group's header (not a button/tab-specific semantic here).
    GroupHeader {
        /// Pane id of active pane in group.
        pane_id: String,
        /// Group index.
        group_index: usize,
    },
    /// Hit a docked tab.
    Tab {
        /// Pane id.
        pane_id: String,
        /// Group index.
        group_index: usize,
    },
    /// Hit docked pane body.
    GroupBody {
        /// Pane id.
        pane_id: String,
        /// Group index.
        group_index: usize,
    },
    /// Hit center content area.
    Center,
    /// Hit floating window title.
    FloatingTitle {
        /// Pane id.
        pane_id: String,
        /// Floating index in arranged order.
        index: usize,
    },
    /// Hit floating resize grip.
    FloatingGrip {
        /// Pane id.
        pane_id: String,
        /// Floating index.
        index: usize,
    },
    /// Hit floating body.
    FloatingBody {
        /// Pane id.
        pane_id: String,
        /// Floating index.
        index: usize,
    },
}

/// Arranged tab slot.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangedTab {
    /// Pane id.
    pub pane_id: String,
    /// Tab rectangle.
    pub rect: Rect,
}

/// Arranged docked group.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangedGroup {
    /// Group rect.
    pub rect: Rect,
    /// Header rect.
    pub header_rect: Rect,
    /// Body rect.
    pub body_rect: Rect,
    /// Active pane id.
    pub active_pane_id: Option<String>,
    /// Pane ids in group order.
    pub pane_ids: Vec<String>,
    /// Tab slots.
    pub tabs: Vec<ArrangedTab>,
    /// Whether center slot.
    pub is_center_slot: bool,
}

/// Arranged splitter.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangedSplitter {
    /// Visual rect.
    pub visual_rect: Rect,
    /// Hit rect.
    pub hit_rect: Rect,
    /// Orientation.
    pub orientation: DockSplitOrientation,
    /// Split ratio (current).
    pub ratio: f32,
    /// Usable extent excluding splitter thickness.
    pub available_extent: f32,
    /// First min extent.
    pub first_min: f32,
    /// Second min extent.
    pub second_min: f32,
    /// Path to split node (root->... index: 0=first,1=second).
    path: Vec<u8>,
}

/// Arranged floating pane.
#[derive(Clone, Debug, PartialEq)]
pub struct ArrangedFloating {
    /// Pane id.
    pub pane_id: String,
    /// Window rect.
    pub window_rect: Rect,
    /// Title rect.
    pub title_rect: Rect,
    /// Body rect.
    pub body_rect: Rect,
    /// Resize grip rect.
    pub grip_rect: Rect,
}

#[derive(Clone, Debug)]
struct DragState {
    mode: DragMode,
    press_point: Vec2,
    pointer: Vec2,
    splitter_index: Option<usize>,
    splitter_start_ratio: f32,
    pane_id: Option<String>,
    floating_index: Option<usize>,
    float_start_x: f32,
    float_start_y: f32,
    float_start_w: f32,
    float_start_h: f32,
    active_drop: Option<DockDropTarget>,
    active_drop_targets_center_edge: bool,
    layout_dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragMode {
    None,
    Splitter,
    HeaderArmed,
    DragPane,
    FloatingMove,
    FloatingResize,
}

impl Default for DragState {
    fn default() -> Self {
        Self {
            mode: DragMode::None,
            press_point: Vec2::ZERO,
            pointer: Vec2::ZERO,
            splitter_index: None,
            splitter_start_ratio: 0.5,
            pane_id: None,
            floating_index: None,
            float_start_x: 0.0,
            float_start_y: 0.0,
            float_start_w: 0.0,
            float_start_h: 0.0,
            active_drop: None,
            active_drop_targets_center_edge: false,
            layout_dirty: false,
        }
    }
}

/// Dock workspace state and layout engine.
#[derive(Clone, Debug, Default)]
pub struct DockWorkspace {
    panes: Vec<DockPane>,
    pane_map: HashMap<String, usize>,
    layout: DockLayoutState,
    pre_float_docked_placements: HashMap<String, DockSavedPlacement>,
    has_center_slot: bool,

    arranged_groups: Vec<ArrangedGroup>,
    arranged_splitters: Vec<ArrangedSplitter>,
    arranged_floating: Vec<ArrangedFloating>,
    arranged_content: Rect,
    arranged_center: Option<Rect>,
    active_pane_id: Option<String>,
    attached_zones: Vec<DockExternalZone>,
    drag: DragState,
}

impl DockWorkspace {
    /// Creates an empty workspace.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registered panes.
    pub fn panes(&self) -> &[DockPane] {
        &self.panes
    }

    /// Returns a pane by id.
    pub fn pane(&self, id: &str) -> Option<&DockPane> {
        self.pane_map.get(id).and_then(|&i| self.panes.get(i))
    }

    /// Current active pane id.
    pub fn active_pane_id(&self) -> Option<&str> {
        self.active_pane_id.as_deref()
    }

    /// Current layout state.
    pub fn layout_state(&self) -> &DockLayoutState {
        &self.layout
    }

    /// Arranged docked groups from last `arrange`.
    pub fn arranged_groups(&self) -> &[ArrangedGroup] {
        &self.arranged_groups
    }

    /// Arranged splitters from last `arrange`.
    pub fn arranged_splitters(&self) -> &[ArrangedSplitter] {
        &self.arranged_splitters
    }

    /// Arranged floating windows from last `arrange`.
    pub fn arranged_floating(&self) -> &[ArrangedFloating] {
        &self.arranged_floating
    }

    /// Arranged center rect, if any.
    pub fn arranged_center(&self) -> Option<Rect> {
        self.arranged_center
    }

    /// Edge of the split occupied by a pane that is alone in its group.
    pub fn pane_split_side(&self, pane_id: &str) -> Option<DockSide> {
        let root = self.layout.root.as_ref();
        let (group, parent, first) = Self::find_leaf_and_parent_path(root, pane_id)?;
        if group.is_center_slot || group.pane_ids.len() != 1 {
            return None;
        }
        let DockLayoutNode::Split(split) = Self::node_at_path_ref(root, &parent?)? else {
            return None;
        };
        Some(match (split.orientation, first) {
            (DockSplitOrientation::Horizontal, true) => DockSide::Left,
            (DockSplitOrientation::Horizontal, false) => DockSide::Right,
            (DockSplitOrientation::Vertical, true) => DockSide::Top,
            (DockSplitOrientation::Vertical, false) => DockSide::Bottom,
        })
    }

    /// Enables or disables the center slot.
    pub fn set_has_center_slot(&mut self, has: bool) {
        if self.has_center_slot == has {
            return;
        }
        self.has_center_slot = has;
        if has {
            self.ensure_center_slot_exists();
        }
        // When disabling, keep layout as-is; center slot may remain until removed by operations.
    }

    /// Whether a center slot is enabled.
    pub fn has_center_slot(&self) -> bool {
        self.has_center_slot
    }

    /// Registers a pane.
    pub fn register_pane(&mut self, pane: DockPane) -> Result<(), String> {
        if pane.id.trim().is_empty() {
            return Err("pane id must not be empty".into());
        }
        if self.pane_map.contains_key(&pane.id) {
            return Err(format!("pane '{}' is already registered", pane.id));
        }
        let id = pane.id.clone();
        let idx = self.panes.len();
        self.panes.push(pane);
        self.pane_map.insert(id.clone(), idx);
        let pane_clone = self.panes[idx].clone();
        self.place_registered_pane_if_missing(&pane_clone);
        Ok(())
    }

    /// Removes a pane.
    pub fn unregister_pane(&mut self, id: &str) -> bool {
        let Some(idx) = self.pane_map.get(id).copied() else {
            return false;
        };
        let pane_id = self.panes[idx].id.clone();
        self.layout.external_zones.remove(&pane_id);
        self.remove_pane_from_tree_and_floating(&pane_id);
        self.layout.visibility.remove(&pane_id);
        self.layout.remembered_placements.remove(&pane_id);
        self.pre_float_docked_placements.remove(&pane_id);
        if self.active_pane_id.as_deref() == Some(&pane_id) {
            self.active_pane_id = None;
        }
        self.panes.remove(idx);
        self.pane_map.clear();
        for (i, p) in self.panes.iter().enumerate() {
            self.pane_map.insert(p.id.clone(), i);
        }
        true
    }

    /// Returns whether a pane is visible.
    pub fn is_pane_visible(&self, id: &str) -> bool {
        self.pane_map.contains_key(id) && self.layout.visibility.get(id).copied().unwrap_or(false)
    }

    /// Toggles pane visibility.
    pub fn toggle_pane(&mut self, id: &str) -> bool {
        if !self.pane_map.contains_key(id) {
            return false;
        }
        let visible = self.is_pane_visible(id);
        self.set_pane_visible(id, !visible)
    }

    /// Shows or hides a pane, preserving placement.
    pub fn set_pane_visible(&mut self, id: &str, visible: bool) -> bool {
        let Some(pane) = self.pane(id).cloned() else {
            return false;
        };
        let was_visible = self.is_pane_visible(id);
        if was_visible == visible
            && (if visible {
                self.is_pane_in_layout(id)
            } else {
                !self.is_pane_in_layout(id)
            })
        {
            return true;
        }
        if !visible {
            self.capture_remembered_placement(id);
            self.remove_pane_from_tree_and_floating(id);
            self.layout.visibility.insert(id.to_owned(), false);
            if self.active_pane_id.as_deref() == Some(id) {
                self.active_pane_id = None;
            }
        } else {
            self.layout.visibility.insert(id.to_owned(), true);
            if !self.is_pane_in_layout(id) {
                self.restore_pane_from_placement(&pane);
            }
            self.set_active_pane(Some(id));
        }
        true
    }

    /// Shows, activates and focuses (marks active) a pane.
    pub fn focus_pane(&mut self, id: &str) -> bool {
        if !self.pane_map.contains_key(id) {
            return false;
        }
        if !self.is_pane_visible(id) {
            self.set_pane_visible(id, true);
        }
        if let Some(group) = Self::find_tab_group_containing_mut(self.layout.root.as_mut(), id) {
            group.active_pane_id = Some(id.to_owned());
        } else {
            self.bring_floating_to_front(id);
        }
        self.set_active_pane(Some(id));
        true
    }

    fn set_active_pane(&mut self, pane_id: Option<&str>) {
        let next = pane_id.map(ToOwned::to_owned);
        if self.active_pane_id == next {
            return;
        }
        self.active_pane_id = next;
    }

    /// Docks a pane to a side relative to an optional target pane.
    pub fn dock_pane_to(
        &mut self,
        pane_id: &str,
        side: DockSide,
        target_pane_id: Option<&str>,
        ratio: f32,
    ) -> bool {
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        if side == DockSide::Float {
            return self.float_pane(pane_id, None);
        }
        if !pane.can_dock {
            return false;
        }
        let _was_visible = self.is_pane_visible(pane_id);
        self.remove_pane_from_tree_and_floating(pane_id);
        self.layout.visibility.insert(pane_id.to_owned(), true);

        if side == DockSide::Center {
            if let Some(target) = target_pane_id {
                if let Some(group) =
                    Self::find_tab_group_containing_mut(self.layout.root.as_mut(), target)
                {
                    if !group.is_center_slot {
                        Self::add_pane_to_tab_group(group, pane_id.to_owned(), true);
                    } else if let Some(existing) =
                        Self::find_first_dock_group_mut(self.layout.root.as_mut())
                    {
                        Self::add_pane_to_tab_group(existing, pane_id.to_owned(), true);
                    } else {
                        self.dock_pane_at_root(pane_id.to_owned(), DockSide::Left, ratio);
                    }
                } else if let Some(existing) =
                    Self::find_first_dock_group_mut(self.layout.root.as_mut())
                {
                    Self::add_pane_to_tab_group(existing, pane_id.to_owned(), true);
                } else {
                    self.dock_pane_at_root(pane_id.to_owned(), DockSide::Left, ratio);
                }
            } else if let Some(existing) =
                Self::find_first_dock_group_mut(self.layout.root.as_mut())
            {
                Self::add_pane_to_tab_group(existing, pane_id.to_owned(), true);
            } else {
                self.dock_pane_at_root(pane_id.to_owned(), DockSide::Left, ratio);
            }
        } else if let Some(target) = target_pane_id {
            let mut path = Vec::new();
            if Self::find_group_path(self.layout.root.as_ref(), target, &mut path) {
                // Don't split center slot via tab target path unless it's the center itself; match C# behavior.
                self.split_node_with_pane(&path, pane_id.to_owned(), side, ratio);
            } else {
                self.dock_pane_at_root(pane_id.to_owned(), side, ratio);
            }
        } else {
            self.dock_pane_at_root(pane_id.to_owned(), side, ratio);
        }

        self.set_active_pane(Some(pane_id));
        self.capture_remembered_placement(pane_id);
        true
    }

    /// Floats a pane with optional explicit bounds (workspace coordinates).
    pub fn float_pane(&mut self, pane_id: &str, bounds: Option<Rect>) -> bool {
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        if !pane.can_float {
            return false;
        }
        if Self::find_tab_group_containing(self.layout.root.as_ref(), pane_id).is_some() {
            self.capture_remembered_placement(pane_id);
            if let Some(saved) = self.layout.remembered_placements.get(pane_id).cloned() {
                if saved.side != DockSide::Float {
                    self.pre_float_docked_placements
                        .insert(pane_id.to_owned(), saved);
                }
            }
        }
        let remembered_float = self
            .layout
            .remembered_placements
            .get(pane_id)
            .and_then(|s| s.floating_bounds.clone());
        self.remove_pane_from_tree_and_floating(pane_id);
        self.layout.visibility.insert(pane_id.to_owned(), true);

        let mut floating = self.create_floating_state(&pane, bounds, remembered_float.as_ref());
        self.clamp_floating_state(&mut floating, &pane);
        self.layout.floating.push(floating);
        self.set_active_pane(Some(pane_id));
        self.capture_remembered_placement(pane_id);
        true
    }

    /// Docks a currently floating pane back to its remembered docked placement.
    pub fn redock_floating_pane(&mut self, pane_id: &str) -> bool {
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        if !pane.can_dock {
            return false;
        }
        let is_floating = self.layout.floating.iter().any(|f| f.pane_id == pane_id);
        if !is_floating {
            return false;
        }
        // Save floating bounds.
        self.capture_remembered_placement(pane_id);
        let mut placement = self
            .pre_float_docked_placements
            .get(pane_id)
            .cloned()
            .or_else(|| self.layout.remembered_placements.get(pane_id).cloned());
        if let Some(p) = placement.as_mut() {
            if p.side == DockSide::Float {
                p.side = pane.default_side;
            }
        } else {
            placement = Some(DockSavedPlacement {
                side: if pane.default_side == DockSide::Float {
                    DockSide::Left
                } else {
                    pane.default_side
                },
                anchor_target_is_center: self.has_center_slot,
                ratio: clamp_ratio(pane.default_ratio),
                ..Default::default()
            });
        }
        let placement = placement.unwrap_or_default();
        self.layout
            .remembered_placements
            .insert(pane_id.to_owned(), placement.clone());
        self.pre_float_docked_placements.remove(pane_id);
        // remove from floating but keep visibility
        self.layout.floating.retain(|f| f.pane_id != pane_id);
        self.layout.visibility.insert(pane_id.to_owned(), true);
        self.restore_pane_from_saved_placement(&pane, &placement);
        self.set_active_pane(Some(pane_id));
        true
    }

    /// Captures an independent layout snapshot.
    pub fn capture_layout(&self) -> DockLayoutState {
        self.layout.deep_clone()
    }

    /// Applies a layout state, sanitizing unknown/duplicate panes.
    pub fn apply_layout(&mut self, state: DockLayoutState) {
        let sanitized = self.sanitize_incoming_state(&state);
        self.layout = sanitized;
        self.layout.version = DockLayoutState::CURRENT_VERSION;
        if self.has_center_slot {
            self.ensure_center_slot_exists();
        }
        let panes: Vec<DockPane> = self.panes.clone();
        for pane in &panes {
            self.place_registered_pane_if_missing(pane);
        }
        self.clamp_all_floating_to_workspace();
    }

    /// Serializes current layout to JSON.
    pub fn save_layout_json(&self) -> Result<String, serde_json::Error> {
        self.capture_layout().to_json_pretty()
    }

    /// Loads layout from JSON. Returns false on parse error.
    pub fn load_layout_json(&mut self, json: &str) -> bool {
        match DockLayoutState::from_json(json) {
            Ok(state) => {
                self.apply_layout(state);
                true
            }
            Err(_) => false,
        }
    }

    fn place_registered_pane_if_missing(&mut self, pane: &DockPane) {
        let visible = *self
            .layout
            .visibility
            .get(&pane.id)
            .unwrap_or(&pane.default_visible);
        self.layout
            .visibility
            .entry(pane.id.clone())
            .or_insert(visible);
        if !visible {
            self.remove_pane_from_tree_and_floating(&pane.id);
            if !self.layout.remembered_placements.contains_key(&pane.id) {
                self.layout.remembered_placements.insert(
                    pane.id.clone(),
                    DockSavedPlacement {
                        side: pane.default_side,
                        anchor_target_is_center: self.has_center_slot,
                        ratio: clamp_ratio(pane.default_ratio),
                        floating_bounds: if pane.default_side == DockSide::Float {
                            Some(self.create_floating_state(pane, None, None))
                        } else {
                            None
                        },
                        ..Default::default()
                    },
                );
            }
            return;
        }
        if self.is_pane_in_layout(&pane.id) {
            return;
        }
        let pane = pane.clone();
        self.restore_pane_from_placement(&pane);
    }

    fn is_pane_in_layout(&self, pane_id: &str) -> bool {
        if self.layout.external_zones.contains_key(pane_id) {
            return true;
        }
        if Self::find_tab_group_containing(self.layout.root.as_ref(), pane_id).is_some() {
            return true;
        }
        self.layout.floating.iter().any(|f| f.pane_id == pane_id)
    }

    fn ensure_center_slot_exists(&mut self) {
        if Self::find_center_slot(self.layout.root.as_ref()).is_some() {
            return;
        }
        let center = DockLayoutNode::Tabs(DockTabGroupNode::center_slot());
        let Some(root) = self.layout.root.take() else {
            self.layout.root = Some(center);
            return;
        };
        // Preserve single-pane default side relative to center.
        if let DockLayoutNode::Tabs(single) = &root {
            if single.pane_ids.len() == 1 {
                if let Some(pane) = self.pane(&single.pane_ids[0]).cloned() {
                    let side = match pane.default_side {
                        DockSide::Center | DockSide::Float => DockSide::Left,
                        s => s,
                    };
                    let orient = match side {
                        DockSide::Left | DockSide::Right => DockSplitOrientation::Horizontal,
                        _ => DockSplitOrientation::Vertical,
                    };
                    let first_is_pane = matches!(side, DockSide::Left | DockSide::Top);
                    let r = clamp_ratio(pane.default_ratio);
                    let pane_node = root;
                    let center_node = DockLayoutNode::Tabs(DockTabGroupNode::center_slot());
                    let (first, second) = if first_is_pane {
                        (pane_node, center_node)
                    } else {
                        (center_node, pane_node)
                    };
                    self.layout.root = Some(DockLayoutNode::Split(DockSplitNode {
                        orientation: orient,
                        ratio: if first_is_pane { r } else { 1.0 - r },
                        first: Box::new(first),
                        second: Box::new(second),
                    }));
                    return;
                }
            }
        }
        self.layout.root = Some(DockLayoutNode::Split(DockSplitNode {
            orientation: DockSplitOrientation::Horizontal,
            ratio: 0.25,
            first: Box::new(root),
            second: Box::new(center),
        }));
    }

    fn remove_pane_from_tree_and_floating(&mut self, pane_id: &str) {
        self.layout.external_zones.remove(pane_id);
        self.layout.floating.retain(|f| f.pane_id != pane_id);
        let root = self.layout.root.take();
        self.layout.root = Self::remove_pane_recursive(root, pane_id);
    }

    fn remove_pane_recursive(
        node: Option<DockLayoutNode>,
        pane_id: &str,
    ) -> Option<DockLayoutNode> {
        let Some(node) = node else {
            return None;
        };
        match node {
            DockLayoutNode::Tabs(mut group) => {
                if let Some(idx) = group.pane_ids.iter().position(|id| id == pane_id) {
                    group.pane_ids.remove(idx);
                    if group.active_pane_id.as_deref() == Some(pane_id) {
                        group.active_pane_id = if group.pane_ids.is_empty() {
                            None
                        } else {
                            Some(group.pane_ids[idx.min(group.pane_ids.len() - 1)].clone())
                        };
                    }
                }
                if group.pane_ids.is_empty() && !group.is_center_slot {
                    None
                } else {
                    Some(DockLayoutNode::Tabs(group))
                }
            }
            DockLayoutNode::Split(mut split) => {
                let first = Self::remove_pane_recursive(Some(*split.first), pane_id);
                let second = Self::remove_pane_recursive(Some(*split.second), pane_id);
                match (first, second) {
                    (None, Some(s)) => Some(s),
                    (Some(f), None) => Some(f),
                    (Some(f), Some(s)) => {
                        split.first = Box::new(f);
                        split.second = Box::new(s);
                        Some(DockLayoutNode::Split(split))
                    }
                    (None, None) => None,
                }
            }
        }
    }

    fn find_tab_group_containing<'a>(
        node: Option<&'a DockLayoutNode>,
        pane_id: &str,
    ) -> Option<&'a DockTabGroupNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                if group.pane_ids.iter().any(|id| id == pane_id) {
                    Some(group)
                } else {
                    None
                }
            }
            DockLayoutNode::Split(split) => {
                Self::find_tab_group_containing(Some(&split.first), pane_id)
                    .or_else(|| Self::find_tab_group_containing(Some(&split.second), pane_id))
            }
        }
    }

    fn find_tab_group_containing_mut<'a>(
        node: Option<&'a mut DockLayoutNode>,
        pane_id: &str,
    ) -> Option<&'a mut DockTabGroupNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                if group.pane_ids.iter().any(|id| id == pane_id) {
                    Some(group)
                } else {
                    None
                }
            }
            DockLayoutNode::Split(split) => {
                if Self::find_tab_group_containing(Some(&split.first), pane_id).is_some() {
                    return Self::find_tab_group_containing_mut(Some(&mut split.first), pane_id);
                }
                if Self::find_tab_group_containing(Some(&split.second), pane_id).is_some() {
                    return Self::find_tab_group_containing_mut(Some(&mut split.second), pane_id);
                }
                None
            }
        }
    }

    fn find_center_slot<'a>(node: Option<&'a DockLayoutNode>) -> Option<&'a DockTabGroupNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                if group.is_center_slot {
                    Some(group)
                } else {
                    None
                }
            }
            DockLayoutNode::Split(split) => Self::find_center_slot(Some(&split.first))
                .or_else(|| Self::find_center_slot(Some(&split.second))),
        }
    }

    fn find_first_dock_group_mut<'a>(
        node: Option<&'a mut DockLayoutNode>,
    ) -> Option<&'a mut DockTabGroupNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                if !group.is_center_slot && !group.pane_ids.is_empty() {
                    Some(group)
                } else {
                    None
                }
            }
            DockLayoutNode::Split(split) => {
                if Self::find_first_dock_group(Some(&split.first)).is_some() {
                    return Self::find_first_dock_group_mut(Some(&mut split.first));
                }
                if Self::find_first_dock_group(Some(&split.second)).is_some() {
                    return Self::find_first_dock_group_mut(Some(&mut split.second));
                }
                None
            }
        }
    }
    fn find_first_dock_group<'a>(node: Option<&'a DockLayoutNode>) -> Option<&'a DockTabGroupNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                if !group.is_center_slot && !group.pane_ids.is_empty() {
                    Some(group)
                } else {
                    None
                }
            }
            DockLayoutNode::Split(split) => Self::find_first_dock_group(Some(&split.first))
                .or_else(|| Self::find_first_dock_group(Some(&split.second))),
        }
    }

    fn find_first_pane_id(node: Option<&DockLayoutNode>) -> Option<String> {
        match node? {
            DockLayoutNode::Tabs(group) => group.pane_ids.first().cloned(),
            DockLayoutNode::Split(split) => Self::find_first_pane_id(Some(&split.first))
                .or_else(|| Self::find_first_pane_id(Some(&split.second))),
        }
    }

    fn collect_pane_ids(node: Option<&DockLayoutNode>, out: &mut Vec<String>) {
        match node {
            Some(DockLayoutNode::Tabs(group)) => out.extend(group.pane_ids.iter().cloned()),
            Some(DockLayoutNode::Split(split)) => {
                Self::collect_pane_ids(Some(&split.first), out);
                Self::collect_pane_ids(Some(&split.second), out);
            }
            None => {}
        }
    }

    fn add_pane_to_tab_group(group: &mut DockTabGroupNode, pane_id: String, make_active: bool) {
        if !group.pane_ids.iter().any(|id| id == &pane_id) {
            group.pane_ids.push(pane_id.clone());
        }
        if make_active || group.active_pane_id.is_none() {
            group.active_pane_id = Some(pane_id);
        }
    }

    fn find_group_path(node: Option<&DockLayoutNode>, pane_id: &str, path: &mut Vec<u8>) -> bool {
        match node {
            Some(DockLayoutNode::Tabs(group)) => group.pane_ids.iter().any(|id| id == pane_id),
            Some(DockLayoutNode::Split(split)) => {
                path.push(0);
                if Self::find_group_path(Some(&split.first), pane_id, path) {
                    return true;
                }
                path.pop();
                path.push(1);
                if Self::find_group_path(Some(&split.second), pane_id, path) {
                    return true;
                }
                path.pop();
                false
            }
            None => false,
        }
    }

    fn find_center_path(node: Option<&DockLayoutNode>, path: &mut Vec<u8>) -> bool {
        match node {
            Some(DockLayoutNode::Tabs(group)) => group.is_center_slot,
            Some(DockLayoutNode::Split(split)) => {
                path.push(0);
                if Self::find_center_path(Some(&split.first), path) {
                    return true;
                }
                path.pop();
                path.push(1);
                if Self::find_center_path(Some(&split.second), path) {
                    return true;
                }
                path.pop();
                false
            }
            None => false,
        }
    }

    fn node_at_path_mut<'a>(node: &'a mut DockLayoutNode, path: &[u8]) -> &'a mut DockLayoutNode {
        if path.is_empty() {
            return node;
        }
        match node {
            DockLayoutNode::Split(split) => {
                let child = if path[0] == 0 {
                    &mut *split.first
                } else {
                    &mut *split.second
                };
                Self::node_at_path_mut(child, &path[1..])
            }
            _ => node,
        }
    }

    fn find_lowest_common_ancestor_path(
        &self,
        pane_ids: Option<&[String]>,
        include_center: bool,
    ) -> Option<(Vec<u8>, bool)> {
        fn contains_any(
            node: &DockLayoutNode,
            pane_ids: Option<&[String]>,
            include_center: bool,
        ) -> bool {
            match node {
                DockLayoutNode::Tabs(group) => {
                    if include_center && group.is_center_slot {
                        return true;
                    }
                    if let Some(ids) = pane_ids {
                        ids.iter().any(|id| group.pane_ids.iter().any(|p| p == id))
                    } else {
                        false
                    }
                }
                DockLayoutNode::Split(split) => {
                    contains_any(&split.first, pane_ids, include_center)
                        || contains_any(&split.second, pane_ids, include_center)
                }
            }
        }
        fn rec(
            node: &DockLayoutNode,
            path: &mut Vec<u8>,
            pane_ids: Option<&[String]>,
            include_center: bool,
        ) -> Option<(Vec<u8>, bool)> {
            match node {
                DockLayoutNode::Tabs(group) => {
                    let is_center = include_center && group.is_center_slot;
                    let has = is_center
                        || pane_ids.is_some_and(|ids| {
                            ids.iter().any(|id| group.pane_ids.iter().any(|p| p == id))
                        });
                    if has {
                        Some((path.clone(), group.is_center_slot))
                    } else {
                        None
                    }
                }
                DockLayoutNode::Split(split) => {
                    path.push(0);
                    let left = rec(&split.first, path, pane_ids, include_center);
                    path.pop();
                    path.push(1);
                    let right = rec(&split.second, path, pane_ids, include_center);
                    path.pop();
                    match (left, right) {
                        (Some(_), Some(_)) => Some((
                            path.clone(),
                            contains_any(&split.first, None, true)
                                || contains_any(&split.second, None, true),
                        )),
                        (Some(l), None) => Some(l),
                        (None, Some(r)) => Some(r),
                        (None, None) => None,
                    }
                }
            }
        }
        rec(
            self.layout.root.as_ref()?,
            &mut Vec::new(),
            pane_ids,
            include_center,
        )
    }

    fn replace_node_at_path(
        node: DockLayoutNode,
        path: &[u8],
        new_node: DockLayoutNode,
    ) -> DockLayoutNode {
        if path.is_empty() {
            return new_node;
        }
        match node {
            DockLayoutNode::Split(mut split) => {
                if path[0] == 0 {
                    *split.first = Self::replace_node_at_path(*split.first, &path[1..], new_node);
                } else {
                    *split.second = Self::replace_node_at_path(*split.second, &path[1..], new_node);
                }
                DockLayoutNode::Split(split)
            }
            other => other,
        }
    }

    fn split_node_with_pane(
        &mut self,
        target_path: &[u8],
        pane_id: String,
        side: DockSide,
        ratio: f32,
    ) {
        let Some(root) = self.layout.root.take() else {
            return;
        };
        let target = Self::clone_node_at_path(&root, target_path);
        let new_leaf = DockLayoutNode::Tabs(DockTabGroupNode::new_tabs(pane_id));
        let orientation = match side {
            DockSide::Left | DockSide::Right => DockSplitOrientation::Horizontal,
            _ => DockSplitOrientation::Vertical,
        };
        let first_is_new = matches!(side, DockSide::Left | DockSide::Top);
        let clamped = clamp_ratio(ratio);
        let split = DockLayoutNode::Split(DockSplitNode {
            orientation,
            ratio: if first_is_new { clamped } else { 1.0 - clamped },
            first: Box::new(if first_is_new {
                new_leaf.clone()
            } else {
                target.clone()
            }),
            second: Box::new(if first_is_new { target } else { new_leaf }),
        });
        self.layout.root = Some(Self::replace_node_at_path(root, target_path, split));
    }

    fn clone_node_at_path(node: &DockLayoutNode, path: &[u8]) -> DockLayoutNode {
        if path.is_empty() {
            return node.clone();
        }
        match node {
            DockLayoutNode::Split(split) => {
                let child = if path[0] == 0 {
                    &*split.first
                } else {
                    &*split.second
                };
                Self::clone_node_at_path(child, &path[1..])
            }
            _ => node.clone(),
        }
    }

    fn dock_pane_at_root(&mut self, pane_id: String, side: DockSide, ratio: f32) {
        let new_leaf = DockLayoutNode::Tabs(DockTabGroupNode::new_tabs(pane_id.clone()));
        let Some(root) = self.layout.root.take() else {
            self.layout.root = Some(new_leaf);
            return;
        };
        if side == DockSide::Center {
            self.layout.root = Some(root);
            if let Some(existing) = Self::find_first_dock_group_mut(self.layout.root.as_mut()) {
                Self::add_pane_to_tab_group(existing, pane_id, true);
            } else {
                let root = self.layout.root.take().unwrap();
                self.layout.root = Some(root);
                self.split_root(
                    DockSplitOrientation::Horizontal,
                    true,
                    DockLayoutNode::Tabs(DockTabGroupNode::new_tabs(pane_id)),
                    ratio,
                );
            }
            return;
        }
        let orientation = match side {
            DockSide::Left | DockSide::Right => DockSplitOrientation::Horizontal,
            _ => DockSplitOrientation::Vertical,
        };
        let first_is_new = matches!(side, DockSide::Left | DockSide::Top);
        let clamped = clamp_ratio(ratio);
        self.layout.root = Some(DockLayoutNode::Split(DockSplitNode {
            orientation,
            ratio: if first_is_new { clamped } else { 1.0 - clamped },
            first: Box::new(if first_is_new {
                new_leaf.clone()
            } else {
                root.clone()
            }),
            second: Box::new(if first_is_new { root } else { new_leaf }),
        }));
    }

    fn split_root(
        &mut self,
        orientation: DockSplitOrientation,
        first_is_new: bool,
        new_leaf: DockLayoutNode,
        ratio: f32,
    ) {
        let Some(root) = self.layout.root.take() else {
            self.layout.root = Some(new_leaf);
            return;
        };
        let clamped = clamp_ratio(ratio);
        self.layout.root = Some(DockLayoutNode::Split(DockSplitNode {
            orientation,
            ratio: if first_is_new { clamped } else { 1.0 - clamped },
            first: Box::new(if first_is_new {
                new_leaf.clone()
            } else {
                root.clone()
            }),
            second: Box::new(if first_is_new { root } else { new_leaf }),
        }));
    }

    fn create_floating_state(
        &self,
        pane: &DockPane,
        bounds: Option<Rect>,
        remembered: Option<&DockFloatingState>,
    ) -> DockFloatingState {
        if let Some(rect) = bounds {
            return DockFloatingState {
                pane_id: pane.id.clone(),
                x: rect.x - self.arranged_content.x,
                y: rect.y - self.arranged_content.y,
                width: pane.min_size.x.max(rect.width),
                height: (pane.min_size.y + 24.0).max(rect.height),
            };
        }
        if let Some(rem) = remembered {
            let mut copy = rem.deep_clone();
            copy.pane_id = pane.id.clone();
            return copy;
        }
        let w = pane.min_size.x.max(pane.default_float_size.x);
        let h = (pane.min_size.y + 24.0).max(pane.default_float_size.y);
        let offset = ((self.layout.floating.len() % 5) as f32) * 24.0;
        let ws_w = if self.arranged_content.width > 0.0 {
            self.arranged_content.width
        } else {
            960.0
        };
        let ws_h = if self.arranged_content.height > 0.0 {
            self.arranged_content.height
        } else {
            640.0
        };
        DockFloatingState {
            pane_id: pane.id.clone(),
            x: ((ws_w - w) * 0.5 + offset).max(12.0),
            y: ((ws_h - h) * 0.5 + offset).max(12.0),
            width: w,
            height: h,
        }
    }

    fn clamp_floating_state(&self, fs: &mut DockFloatingState, pane: &DockPane) {
        let min_w = pane.min_size.x;
        let min_h = pane.min_size.y + 24.0;
        if self.arranged_content.width <= 0.0 || self.arranged_content.height <= 0.0 {
            fs.width = fs.width.max(min_w);
            fs.height = fs.height.max(min_h);
            return;
        }
        let max_w = self.arranged_content.width.max(1.0);
        let max_h = self.arranged_content.height.max(1.0);
        fs.width = fs.width.clamp(min_w.min(max_w), max_w);
        fs.height = fs.height.clamp(min_h.min(max_h), max_h);
        fs.x = fs.x.clamp(0.0, (max_w - fs.width).max(0.0));
        fs.y = fs.y.clamp(0.0, (max_h - fs.height).max(0.0));
    }

    fn clamp_all_floating_to_workspace(&mut self) {
        if self.arranged_content.width <= 0.0 || self.arranged_content.height <= 0.0 {
            return;
        }
        let panes: HashMap<String, DockPane> = self
            .panes
            .iter()
            .cloned()
            .map(|p| (p.id.clone(), p))
            .collect();
        let max_w = self.arranged_content.width.max(1.0);
        let max_h = self.arranged_content.height.max(1.0);
        for fs in &mut self.layout.floating {
            if let Some(pane) = panes.get(&fs.pane_id) {
                let min_w = pane.min_size.x;
                let min_h = pane.min_size.y + 24.0;
                fs.width = fs.width.clamp(min_w.min(max_w), max_w);
                fs.height = fs.height.clamp(min_h.min(max_h), max_h);
                fs.x = fs.x.clamp(0.0, (max_w - fs.width).max(0.0));
                fs.y = fs.y.clamp(0.0, (max_h - fs.height).max(0.0));
            }
        }
    }

    fn bring_floating_to_front(&mut self, pane_id: &str) {
        if let Some(pos) = self
            .layout
            .floating
            .iter()
            .position(|f| f.pane_id == pane_id)
        {
            if pos + 1 != self.layout.floating.len() {
                let item = self.layout.floating.remove(pos);
                self.layout.floating.push(item);
            }
        }
    }

    fn capture_remembered_placement(&mut self, pane_id: &str) {
        if let Some(zone) = self.layout.external_zones.get(pane_id).cloned() {
            self.layout.remembered_placements.insert(
                pane_id.to_owned(),
                DockSavedPlacement {
                    side: DockSide::Center,
                    external_zone_id: Some(zone),
                    ..Default::default()
                },
            );
            return;
        }
        if let Some(fs) = self
            .layout
            .floating
            .iter()
            .find(|f| f.pane_id == pane_id)
            .cloned()
        {
            self.layout.remembered_placements.insert(
                pane_id.to_owned(),
                DockSavedPlacement {
                    side: DockSide::Float,
                    floating_bounds: Some(fs),
                    ..Default::default()
                },
            );
            return;
        }
        let Some((group, parent_path, is_first)) =
            Self::find_leaf_and_parent_path(self.layout.root.as_ref(), pane_id)
        else {
            return;
        };
        let mut placement = DockSavedPlacement::default();
        if let Some(parent_path) = parent_path {
            if let Some(DockLayoutNode::Split(parent)) =
                Self::node_at_path_ref(self.layout.root.as_ref(), &parent_path)
            {
                placement.side = match parent.orientation {
                    DockSplitOrientation::Horizontal => {
                        if is_first {
                            DockSide::Left
                        } else {
                            DockSide::Right
                        }
                    }
                    DockSplitOrientation::Vertical => {
                        if is_first {
                            DockSide::Top
                        } else {
                            DockSide::Bottom
                        }
                    }
                };
                placement.ratio = clamp_ratio(if is_first {
                    parent.ratio
                } else {
                    1.0 - parent.ratio
                });
                let sibling = if is_first {
                    &*parent.second
                } else {
                    &*parent.first
                };
                placement.anchor_target_is_center = Self::find_center_slot(Some(sibling)).is_some();
                placement.anchor_pane_id = Self::find_first_pane_id(Some(sibling));
                let mut ids = Vec::new();
                Self::collect_pane_ids(Some(sibling), &mut ids);
                if !ids.is_empty() {
                    placement.anchor_subtree_pane_ids = Some(ids);
                }
            }
        } else if group.pane_ids.len() <= 1 {
            placement.anchor_target_is_center = self.has_center_slot;
        }

        if group.pane_ids.len() > 1 {
            placement.tab_group_pane_ids = Some(group.pane_ids.clone());
            placement.tab_index = group
                .pane_ids
                .iter()
                .position(|id| id == pane_id)
                .map(|i| i as i32)
                .unwrap_or(-1);
            placement.anchor_pane_id = group
                .pane_ids
                .iter()
                .find(|id| id.as_str() != pane_id)
                .cloned();
            placement.side = DockSide::Center;
        }

        self.layout
            .remembered_placements
            .insert(pane_id.to_owned(), placement);
    }

    fn node_at_path_ref<'a>(
        node: Option<&'a DockLayoutNode>,
        path: &[u8],
    ) -> Option<&'a DockLayoutNode> {
        let Some(node) = node else {
            return None;
        };
        if path.is_empty() {
            return Some(node);
        }
        match node {
            DockLayoutNode::Split(split) => {
                let child = if path[0] == 0 {
                    Some(&*split.first)
                } else {
                    Some(&*split.second)
                };
                Self::node_at_path_ref(child, &path[1..])
            }
            _ => Some(node),
        }
    }

    fn find_leaf_and_parent_path<'a>(
        node: Option<&'a DockLayoutNode>,
        pane_id: &str,
    ) -> Option<(&'a DockTabGroupNode, Option<Vec<u8>>, bool)> {
        fn rec<'a>(
            node: Option<&'a DockLayoutNode>,
            pane_id: &str,
            path: &mut Vec<u8>,
            parent_path: Option<Vec<u8>>,
            is_first: bool,
        ) -> Option<(&'a DockTabGroupNode, Option<Vec<u8>>, bool)> {
            match node? {
                DockLayoutNode::Tabs(group) => {
                    if group.pane_ids.iter().any(|id| id == pane_id) {
                        Some((group, parent_path, is_first))
                    } else {
                        None
                    }
                }
                DockLayoutNode::Split(split) => {
                    let my_path = path.clone();
                    path.push(0);
                    let r = rec(
                        Some(&split.first),
                        pane_id,
                        path,
                        Some(my_path.clone()),
                        true,
                    );
                    if r.is_some() {
                        return r;
                    }
                    path.pop();
                    path.push(1);
                    let r = rec(Some(&split.second), pane_id, path, Some(my_path), false);
                    path.pop();
                    r
                }
            }
        }
        rec(node, pane_id, &mut Vec::new(), None, false)
    }

    fn restore_pane_from_placement(&mut self, pane: &DockPane) {
        if let Some(saved) = self.layout.remembered_placements.get(&pane.id).cloned() {
            self.restore_pane_from_saved_placement(pane, &saved);
            return;
        }
        if pane.default_side == DockSide::Float && pane.can_float {
            let floating = self.create_floating_state(pane, None, None);
            let mut f = floating;
            self.clamp_floating_state(&mut f, pane);
            self.layout.floating.push(f);
            return;
        }
        let default_side = if pane.default_side == DockSide::Float {
            DockSide::Left
        } else {
            pane.default_side
        };
        if default_side == DockSide::Center {
            if let Some(group) = Self::find_first_dock_group_mut(self.layout.root.as_mut()) {
                Self::add_pane_to_tab_group(group, pane.id.clone(), true);
                return;
            }
        }
        if let Some(center_path) = {
            let mut p = Vec::new();
            if Self::find_center_path(self.layout.root.as_ref(), &mut p) {
                Some(p)
            } else {
                None
            }
        } {
            if default_side != DockSide::Center {
                self.split_node_with_pane(
                    &center_path,
                    pane.id.clone(),
                    default_side,
                    pane.default_ratio,
                );
                return;
            }
        }
        self.dock_pane_at_root(
            pane.id.clone(),
            if default_side == DockSide::Center {
                DockSide::Left
            } else {
                default_side
            },
            pane.default_ratio,
        );
    }

    fn restore_pane_from_saved_placement(&mut self, pane: &DockPane, saved: &DockSavedPlacement) {
        if saved.side == DockSide::Float && pane.can_float {
            let mut floating =
                self.create_floating_state(pane, None, saved.floating_bounds.as_ref());
            self.clamp_floating_state(&mut floating, pane);
            self.layout.floating.push(floating);
            return;
        }

        if let Some(tab_ids) = &saved.tab_group_pane_ids {
            for sibling in tab_ids {
                if sibling == &pane.id {
                    continue;
                }
                if let Some(group) =
                    Self::find_tab_group_containing_mut(self.layout.root.as_mut(), sibling)
                {
                    if group.is_center_slot {
                        continue;
                    }
                    let insert_at = if saved.tab_index >= 0 {
                        (saved.tab_index as usize).min(group.pane_ids.len())
                    } else {
                        group.pane_ids.len()
                    };
                    group.pane_ids.insert(insert_at, pane.id.clone());
                    group.active_pane_id = Some(pane.id.clone());
                    return;
                }
            }
        }

        if saved
            .anchor_subtree_pane_ids
            .as_ref()
            .is_some_and(|v| !v.is_empty())
            || saved.anchor_target_is_center
        {
            if let Some((lca_path, _)) = self.find_lowest_common_ancestor_path(
                saved.anchor_subtree_pane_ids.as_deref(),
                saved.anchor_target_is_center,
            ) {
                let side = match saved.side {
                    DockSide::Center | DockSide::Float => pane.default_side,
                    s => s,
                };
                if side == DockSide::Center {
                    if let Some(DockLayoutNode::Tabs(group)) =
                        Self::node_at_path_ref(self.layout.root.as_ref(), &lca_path)
                    {
                        if !group.is_center_slot {
                            if let Some(root) = self.layout.root.as_mut() {
                                if let DockLayoutNode::Tabs(group_mut) =
                                    Self::node_at_path_mut(root, &lca_path)
                                {
                                    Self::add_pane_to_tab_group(group_mut, pane.id.clone(), true);
                                    return;
                                }
                            }
                        }
                    }
                } else {
                    self.split_node_with_pane(&lca_path, pane.id.clone(), side, saved.ratio);
                    return;
                }
            }
        }

        if saved.anchor_target_is_center {
            if let Some(center_path) = {
                let mut p = Vec::new();
                if Self::find_center_path(self.layout.root.as_ref(), &mut p) {
                    Some(p)
                } else {
                    None
                }
            } {
                let side = match saved.side {
                    DockSide::Center | DockSide::Float => DockSide::Left,
                    s => s,
                };
                self.split_node_with_pane(&center_path, pane.id.clone(), side, saved.ratio);
                return;
            }
        }

        if let Some(anchor) = &saved.anchor_pane_id {
            if let Some(mut path) = {
                let mut p = Vec::new();
                if Self::find_group_path(self.layout.root.as_ref(), anchor, &mut p) {
                    Some(p)
                } else {
                    None
                }
            } {
                let side = match saved.side {
                    DockSide::Center | DockSide::Float => pane.default_side,
                    s => s,
                };
                if side == DockSide::Center {
                    if let Some(group) =
                        Self::find_tab_group_containing_mut(self.layout.root.as_mut(), anchor)
                    {
                        if !group.is_center_slot {
                            Self::add_pane_to_tab_group(group, pane.id.clone(), true);
                        } else {
                            self.dock_pane_at_root(pane.id.clone(), DockSide::Left, saved.ratio);
                        }
                    }
                } else {
                    self.split_node_with_pane(&path, pane.id.clone(), side, saved.ratio);
                }
                let _ = &mut path;
                return;
            }
        }

        let root_side = match saved.side {
            DockSide::Center | DockSide::Float => DockSide::Left,
            s => s,
        };
        self.dock_pane_at_root(pane.id.clone(), root_side, saved.ratio);
    }

    fn sanitize_incoming_state(&self, incoming: &DockLayoutState) -> DockLayoutState {
        let mut result = DockLayoutState {
            version: DockLayoutState::CURRENT_VERSION,
            ..Default::default()
        };
        let mut seen: HashSet<String> = HashSet::new();
        result.root = self.sanitize_node(incoming.root.clone(), &mut seen);
        for fs in &incoming.floating {
            if fs.pane_id.trim().is_empty() {
                continue;
            }
            let Some(pane) = self.pane(&fs.pane_id) else {
                continue;
            };
            if !seen.insert(fs.pane_id.clone()) {
                continue;
            }
            if !pane.can_float {
                continue;
            }
            result.floating.push(fs.deep_clone());
        }
        for (pane_id, zone_id) in &incoming.external_zones {
            if pane_id.trim().is_empty() || zone_id.trim().is_empty() {
                continue;
            }
            let Some(pane) = self.pane(pane_id) else {
                continue;
            };
            if !pane.can_dock || !seen.insert(pane_id.clone()) {
                continue;
            }
            result
                .external_zones
                .insert(pane_id.clone(), zone_id.clone());
        }
        for (pane_id, visible) in &incoming.visibility {
            if self.pane_map.contains_key(pane_id) {
                result.visibility.insert(pane_id.clone(), *visible);
            }
        }
        for id in &seen {
            result.visibility.insert(id.clone(), true);
        }
        for (pane_id, placement) in &incoming.remembered_placements {
            if self.pane_map.contains_key(pane_id) {
                result
                    .remembered_placements
                    .insert(pane_id.clone(), placement.deep_clone());
            }
        }
        result
    }

    fn sanitize_node(
        &self,
        node: Option<DockLayoutNode>,
        seen: &mut HashSet<String>,
    ) -> Option<DockLayoutNode> {
        match node? {
            DockLayoutNode::Tabs(group) => {
                let mut clean = DockTabGroupNode {
                    pane_ids: Vec::new(),
                    active_pane_id: None,
                    is_center_slot: group.is_center_slot,
                };
                for id in group.pane_ids {
                    if let Some(pane) = self.pane(&id) {
                        if pane.can_dock && seen.insert(id.clone()) {
                            clean.pane_ids.push(id);
                        }
                    }
                }
                if clean.pane_ids.is_empty() && !clean.is_center_slot {
                    return None;
                }
                clean.active_pane_id = group
                    .active_pane_id
                    .filter(|id| clean.pane_ids.iter().any(|p| p == id))
                    .or_else(|| clean.pane_ids.first().cloned());
                Some(DockLayoutNode::Tabs(clean))
            }
            DockLayoutNode::Split(split) => {
                let first = self.sanitize_node(Some(*split.first), seen);
                let second = self.sanitize_node(Some(*split.second), seen);
                match (first, second) {
                    (None, Some(s)) => Some(s),
                    (Some(f), None) => Some(f),
                    (Some(f), Some(s)) => Some(DockLayoutNode::Split(DockSplitNode {
                        orientation: split.orientation,
                        ratio: clamp_ratio(split.ratio),
                        first: Box::new(f),
                        second: Box::new(s),
                    })),
                    (None, None) => None,
                }
            }
        }
    }

    /// Arranges the workspace inside `content` rect.
    pub fn arrange(&mut self, content: Rect, header_height: f32, splitter_size: f32) {
        self.arrange_with_reveals(content, header_height, splitter_size, |_| None);
    }

    /// Arrange with transient (reveal fraction, settled thickness) for sliding leaf panes.
    /// The split ratios and saved placements remain the settled layout.
    pub fn arrange_with_reveals(
        &mut self,
        content: Rect,
        header_height: f32,
        splitter_size: f32,
        reveal: impl Fn(&str) -> Option<(f32, f32)>,
    ) {
        self.arranged_content = content;
        self.arranged_groups.clear();
        self.arranged_splitters.clear();
        self.arranged_floating.clear();
        self.arranged_center = None;
        if content.width <= 0.0 || content.height <= 0.0 {
            return;
        }
        if let Some(root) = self.layout.root.clone() {
            self.arrange_node(
                &root,
                content,
                header_height,
                splitter_size.max(1.0),
                &mut Vec::new(),
                &reveal,
            );
        } else if self.has_center_slot {
            self.arranged_center = Some(content);
        }
        self.clamp_all_floating_to_workspace();
        self.arrange_floating(content, header_height);
    }

    fn arrange_node(
        &mut self,
        node: &DockLayoutNode,
        area: Rect,
        header_height: f32,
        splitter_size: f32,
        path: &mut Vec<u8>,
        reveal: &impl Fn(&str) -> Option<(f32, f32)>,
    ) {
        if area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        let split = match node {
            DockLayoutNode::Tabs(group) => {
                self.arrange_leaf_group(group, area, header_height);
                return;
            }
            DockLayoutNode::Split(split) => split,
        };
        let leaf_reveal = |node: &DockLayoutNode| match node {
            DockLayoutNode::Tabs(group) if !group.is_center_slot && group.pane_ids.len() == 1 => {
                reveal(&group.pane_ids[0]).map(|(t, extent)| (t.clamp(0.0, 1.0), extent.max(0.0)))
            }
            _ => None,
        };
        let first_reveal = leaf_reveal(&split.first);
        let second_reveal = leaf_reveal(&split.second);
        let horizontal = split.orientation == DockSplitOrientation::Horizontal;
        let axis = |v: Vec2| if horizontal { v.x } else { v.y };
        let extent = axis(area.size());
        let first_min =
            axis(self.compute_node_min_size(&split.first, header_height, splitter_size));
        let second_min =
            axis(self.compute_node_min_size(&split.second, header_height, splitter_size));
        let gap = match (first_reveal, second_reveal) {
            (Some((a, _)), Some((b, _))) => splitter_size * a.min(b),
            (Some((t, _)), None) | (None, Some((t, _))) => splitter_size * t,
            (None, None) => splitter_size,
        };
        let usable = (extent - gap).max(0.0);
        let first_extent = match (first_reveal, second_reveal) {
            (Some((t, target)), None) => (t * target).round().clamp(0.0, usable),
            (None, Some((t, target))) => usable - (t * target).round().clamp(0.0, usable),
            (Some((a, first)), Some((b, second))) => {
                // With no center branch, the two tool panes share the space they release.
                let first = (a * first).round();
                let second = (b * second).round();
                if first + second > 0.0 {
                    usable * first / (first + second)
                } else {
                    0.0
                }
            }
            (None, None) => Self::resolve_split_extent(usable, split.ratio, first_min, second_min),
        };
        let second_at = (first_extent + gap).min(extent);
        let segment = |start, length| {
            if horizontal {
                Rect::new(area.x + start, area.y, length, area.height)
            } else {
                Rect::new(area.x, area.y + start, area.width, length)
            }
        };
        if first_reveal.is_none() && second_reveal.is_none() {
            let visual = segment(first_extent, second_at - first_extent);
            let hit_pad = ((8.0 - splitter_size) * 0.5).max(0.0);
            self.arranged_splitters.push(ArrangedSplitter {
                visual_rect: visual,
                hit_rect: segment(
                    first_extent - hit_pad,
                    second_at - first_extent + 2.0 * hit_pad,
                ),
                orientation: split.orientation,
                ratio: split.ratio,
                available_extent: usable.max(1.0),
                first_min,
                second_min,
                path: path.clone(),
            });
        }
        path.push(0);
        self.arrange_node(
            &split.first,
            segment(0.0, first_extent),
            header_height,
            splitter_size,
            path,
            reveal,
        );
        *path.last_mut().unwrap() = 1;
        self.arrange_node(
            &split.second,
            segment(second_at, extent - second_at),
            header_height,
            splitter_size,
            path,
            reveal,
        );
        path.pop();
    }

    fn arrange_leaf_group(&mut self, group: &DockTabGroupNode, area: Rect, header_height: f32) {
        if group.is_center_slot && group.pane_ids.is_empty() {
            self.arranged_center = Some(area);
            self.arranged_groups.push(ArrangedGroup {
                rect: area,
                header_rect: Rect::ZERO,
                body_rect: area,
                active_pane_id: None,
                pane_ids: Vec::new(),
                tabs: Vec::new(),
                is_center_slot: true,
            });
            return;
        }
        if group.pane_ids.is_empty() {
            return;
        }
        let active = self.resolve_active_pane_id(group);
        let header_h = if header_height <= 0.0 {
            0.0
        } else {
            header_height.max(20.0).min(area.height)
        };
        let header_rect = Rect::new(area.x, area.y, area.width, header_h);
        let body_rect = Rect::new(
            area.x,
            header_rect.max().y,
            area.width,
            (area.max().y - header_rect.max().y).max(0.0),
        );
        let mut tabs = Vec::new();
        let tab_w = if group.pane_ids.is_empty() {
            0.0
        } else {
            (area.width / group.pane_ids.len() as f32)
                .max(40.0)
                .min(area.width)
        };
        for (i, id) in group.pane_ids.iter().enumerate() {
            let x = area.x + i as f32 * tab_w;
            let w = if i + 1 == group.pane_ids.len() {
                (area.right() - x).max(0.0)
            } else {
                tab_w.min((area.right() - x).max(0.0))
            };
            tabs.push(ArrangedTab {
                pane_id: id.clone(),
                rect: Rect::new(x, header_rect.y, w, header_rect.height),
            });
        }
        self.arranged_groups.push(ArrangedGroup {
            rect: area,
            header_rect,
            body_rect,
            active_pane_id: active,
            pane_ids: group.pane_ids.clone(),
            tabs,
            is_center_slot: group.is_center_slot,
        });
    }

    fn arrange_floating(&mut self, content: Rect, header_height: f32) {
        for fs in &self.layout.floating {
            if self.pane(&fs.pane_id).is_none() {
                continue;
            }
            let min = Vec2::new(content.x + fs.x, content.y + fs.y);
            let window_rect = Rect::from_min_size(min, Vec2::new(fs.width, fs.height));
            let header_h = header_height.clamp(20.0, window_rect.height.max(20.0));
            let title_rect = Rect::new(window_rect.x, window_rect.y, window_rect.width, header_h);
            let body_rect = Rect::new(
                window_rect.x,
                title_rect.max().y,
                window_rect.width,
                (window_rect.max().y - title_rect.max().y).max(0.0),
            );
            let grip = 14.0;
            let grip_rect = Rect::new(
                window_rect.max().x - grip,
                window_rect.max().y - grip,
                grip,
                grip,
            );
            self.arranged_floating.push(ArrangedFloating {
                pane_id: fs.pane_id.clone(),
                window_rect,
                title_rect,
                body_rect,
                grip_rect,
            });
        }
    }

    fn compute_node_min_size(
        &self,
        node: &DockLayoutNode,
        header_height: f32,
        splitter_size: f32,
    ) -> Vec2 {
        match node {
            DockLayoutNode::Tabs(group) => {
                if group.is_center_slot && group.pane_ids.is_empty() {
                    return CENTER_MIN_SIZE;
                }
                let mut max = Vec2::new(120.0, 60.0);
                for id in &group.pane_ids {
                    if let Some(p) = self.pane(id) {
                        max = max.max(p.min_size);
                    }
                }
                Vec2::new(max.x, max.y + header_height)
            }
            DockLayoutNode::Split(split) => {
                let first = self.compute_node_min_size(&split.first, header_height, splitter_size);
                let second =
                    self.compute_node_min_size(&split.second, header_height, splitter_size);
                match split.orientation {
                    DockSplitOrientation::Horizontal => {
                        Vec2::new(first.x + splitter_size + second.x, first.y.max(second.y))
                    }
                    DockSplitOrientation::Vertical => {
                        Vec2::new(first.x.max(second.x), first.y + splitter_size + second.y)
                    }
                }
            }
        }
    }

    fn resolve_split_extent(usable: f32, ratio: f32, first_min: f32, second_min: f32) -> f32 {
        if usable <= 0.0 {
            return 0.0;
        }
        if first_min + second_min > usable {
            let sum = (first_min + second_min).max(1.0);
            return usable * (first_min / sum);
        }
        let desired = clamp_ratio(ratio) * usable;
        desired.clamp(first_min, usable - second_min)
    }

    fn resolve_active_pane_id(&self, group: &DockTabGroupNode) -> Option<String> {
        if let Some(active) = &group.active_pane_id {
            if group.pane_ids.iter().any(|id| id == active) && self.pane_map.contains_key(active) {
                return Some(active.clone());
            }
        }
        group
            .pane_ids
            .iter()
            .find(|id| self.pane_map.contains_key(*id))
            .cloned()
    }

    /// Hit tests the arranged workspace.
    pub fn hit_test(&self, point: Vec2) -> DockHit {
        // Floating front-to-back.
        for (i, floating) in self.arranged_floating.iter().enumerate().rev() {
            if !floating.window_rect.contains(point) {
                continue;
            }
            if floating.grip_rect.contains(point) {
                return DockHit::FloatingGrip {
                    pane_id: floating.pane_id.clone(),
                    index: i,
                };
            }
            if floating.title_rect.contains(point) {
                return DockHit::FloatingTitle {
                    pane_id: floating.pane_id.clone(),
                    index: i,
                };
            }
            if floating.body_rect.contains(point) {
                return DockHit::FloatingBody {
                    pane_id: floating.pane_id.clone(),
                    index: i,
                };
            }
            return DockHit::FloatingBody {
                pane_id: floating.pane_id.clone(),
                index: i,
            };
        }

        for (index, splitter) in self.arranged_splitters.iter().enumerate() {
            if splitter.hit_rect.contains(point) {
                return DockHit::Splitter { index };
            }
        }

        for (group_index, group) in self.arranged_groups.iter().enumerate() {
            if group.is_center_slot {
                continue;
            }
            if group.header_rect.contains(point) {
                for tab in &group.tabs {
                    if tab.rect.contains(point) {
                        return DockHit::Tab {
                            pane_id: tab.pane_id.clone(),
                            group_index,
                        };
                    }
                }
                if let Some(active) = &group.active_pane_id {
                    return DockHit::GroupHeader {
                        pane_id: active.clone(),
                        group_index,
                    };
                }
            }
        }

        for (group_index, group) in self.arranged_groups.iter().enumerate() {
            if let Some(active) = &group.active_pane_id {
                if group.body_rect.contains(point) {
                    return DockHit::GroupBody {
                        pane_id: active.clone(),
                        group_index,
                    };
                }
            }
        }

        if let Some(center) = self.arranged_center {
            if center.contains(point) {
                return DockHit::Center;
            }
        }

        DockHit::None
    }

    /// Resolves a drop target for a dragging pane.
    pub fn resolve_drop_target(
        &self,
        point: Vec2,
        dragging_pane_id: Option<&str>,
        allow_float_fallback: bool,
    ) -> Option<DockDropTarget> {
        let mut _targets_center_edge = false;
        self.resolve_drop_target_core(
            point,
            dragging_pane_id,
            allow_float_fallback,
            &mut _targets_center_edge,
        )
    }

    fn resolve_drop_target_core(
        &self,
        point: Vec2,
        pane_id: Option<&str>,
        allow_float_fallback: bool,
        targets_center_edge: &mut bool,
    ) -> Option<DockDropTarget> {
        *targets_center_edge = false;
        let pane = pane_id.and_then(|id| self.pane(id));
        let can_dock = pane.map(|p| p.can_dock).unwrap_or(true);
        let can_float = pane.map(|p| p.can_float).unwrap_or(true);

        if !can_dock {
            return if can_float && allow_float_fallback {
                Some(self.create_float_drop_target(pane, point))
            } else {
                None
            };
        }

        // Workspace outer edges.
        if self.arranged_content.width > WORKSPACE_EDGE_MARGIN * 2.0
            && self.arranged_content.height > WORKSPACE_EDGE_MARGIN * 2.0
            && self.arranged_content.contains(point)
        {
            let d_left = point.x - self.arranged_content.x;
            let d_right = self.arranged_content.max().x - point.x;
            let d_top = point.y - self.arranged_content.y;
            let d_bottom = self.arranged_content.max().y - point.y;
            let best = d_left.min(d_right).min(d_bottom).min(d_top);
            if best <= WORKSPACE_EDGE_MARGIN {
                let zone = if best == d_left {
                    DockDropZone::WorkspaceLeft
                } else if best == d_right {
                    DockDropZone::WorkspaceRight
                } else if best == d_top {
                    DockDropZone::WorkspaceTop
                } else {
                    DockDropZone::WorkspaceBottom
                };
                return Some(DockDropTarget::new(
                    None,
                    zone,
                    Self::edge_preview(self.arranged_content, zone),
                ));
            }
        }

        // Center slot.
        if let Some(center) = self.arranged_center {
            if center.contains(point) {
                if let Some(edge) = Self::try_resolve_edge_zone(center, point) {
                    *targets_center_edge = true;
                    return Some(DockDropTarget::new(
                        None,
                        edge,
                        Self::edge_preview(center, edge),
                    ));
                }
                if let Some(external) = self.try_resolve_external_zone(point) {
                    return Some(external);
                }
                return if can_float && allow_float_fallback {
                    Some(self.create_float_drop_target(pane, point))
                } else {
                    None
                };
            }
        }

        // Docked groups.
        for group in &self.arranged_groups {
            if group.is_center_slot || !group.rect.contains(point) {
                continue;
            }
            let is_sole_self = pane_id.is_some()
                && group.pane_ids.len() == 1
                && group.pane_ids.first().map(String::as_str) == pane_id;
            if is_sole_self {
                return None;
            }
            let target_id = group
                .active_pane_id
                .clone()
                .or_else(|| group.pane_ids.first().cloned());
            let Some(target_id) = target_id else {
                continue;
            };
            if group.header_rect.contains(point) {
                return Some(DockDropTarget::new(
                    Some(target_id),
                    DockDropZone::Tab,
                    group.rect,
                ));
            }
            if let Some(edge) = Self::try_resolve_edge_zone(group.body_rect, point) {
                return Some(DockDropTarget::new(
                    Some(target_id),
                    edge,
                    Self::edge_preview(group.rect, edge),
                ));
            }
            return Some(DockDropTarget::new(
                Some(target_id),
                DockDropZone::Tab,
                group.rect,
            ));
        }

        if let Some(external) = self.try_resolve_external_zone(point) {
            return Some(external);
        }

        if can_float && allow_float_fallback {
            Some(self.create_float_drop_target(pane, point))
        } else {
            None
        }
    }

    fn try_resolve_external_zone(&self, point: Vec2) -> Option<DockDropTarget> {
        for zone in self.attached_zones.iter().rev() {
            if zone.bounds.width <= 0.0
                || zone.bounds.height <= 0.0
                || !zone.bounds.contains(point)
            {
                continue;
            }
            let preview = Self::preview_for_external_zone(zone.bounds, zone.preview_side);
            let label = (!zone.label.is_empty()).then(|| zone.label.clone());
            return Some(DockDropTarget::external_with_label(
                zone.zone_id.clone(),
                label,
                preview,
            ));
        }
        None
    }

    /// Preview rectangle for an external dock zone in Y-down coordinates (C# `PreviewForExternalZone`).
    fn preview_for_external_zone(bounds: Rect, side: DockSide) -> Rect {
        match side {
            DockSide::Left => Rect::new(bounds.x, bounds.y, bounds.width * 0.5, bounds.height),
            DockSide::Right => Rect::new(
                bounds.max().x - bounds.width * 0.5,
                bounds.y,
                bounds.width * 0.5,
                bounds.height,
            ),
            DockSide::Top => Rect::new(bounds.x, bounds.y, bounds.width, bounds.height * 0.5),
            DockSide::Bottom => Rect::new(
                bounds.x,
                bounds.max().y - bounds.height * 0.5,
                bounds.width,
                bounds.height * 0.5,
            ),
            DockSide::Center | DockSide::Float => bounds,
        }
    }

    fn create_float_drop_target(&self, pane: Option<&DockPane>, point: Vec2) -> DockDropTarget {
        let header_h = 24.0;
        let (w, h) = if let Some(p) = pane {
            (
                p.min_size.x.max(p.default_float_size.x),
                (p.min_size.y + header_h).max(p.default_float_size.y),
            )
        } else {
            (320.0, 240.0)
        };
        let rect = Rect::new(point.x - w * 0.5, point.y - header_h * 0.5, w, h);
        DockDropTarget::new(None, DockDropZone::Float, rect)
    }

    fn try_resolve_edge_zone(area: Rect, point: Vec2) -> Option<DockDropZone> {
        let dx_left = (point.x - area.x) / area.width.max(1.0);
        let dx_right = (area.max().x - point.x) / area.width.max(1.0);
        let dy_top = (point.y - area.y) / area.height.max(1.0);
        let dy_bottom = (area.max().y - point.y) / area.height.max(1.0);
        let min_norm = dx_left.min(dx_right).min(dy_bottom).min(dy_top);
        if min_norm > EDGE_FRACTION {
            return None;
        }
        Some(if min_norm == dx_left {
            DockDropZone::Left
        } else if min_norm == dx_right {
            DockDropZone::Right
        } else if min_norm == dy_top {
            DockDropZone::Top
        } else {
            DockDropZone::Bottom
        })
    }

    fn edge_preview(area: Rect, zone: DockDropZone) -> Rect {
        match zone {
            DockDropZone::Left => Rect::new(area.x, area.y, area.width * 0.5, area.height),
            DockDropZone::Right => Rect::new(
                area.x + area.width * 0.5,
                area.y,
                area.width * 0.5,
                area.height,
            ),
            DockDropZone::Top => Rect::new(area.x, area.y, area.width, area.height * 0.5),
            DockDropZone::Bottom => Rect::new(
                area.x,
                area.y + area.height * 0.5,
                area.width,
                area.height * 0.5,
            ),
            DockDropZone::WorkspaceLeft => {
                Rect::new(area.x, area.y, area.width * 0.25, area.height)
            }
            DockDropZone::WorkspaceRight => Rect::new(
                area.max().x - area.width * 0.25,
                area.y,
                area.width * 0.25,
                area.height,
            ),
            DockDropZone::WorkspaceTop => Rect::new(area.x, area.y, area.width, area.height * 0.25),
            DockDropZone::WorkspaceBottom => Rect::new(
                area.x,
                area.max().y - area.height * 0.25,
                area.width,
                area.height * 0.25,
            ),
            _ => area,
        }
    }

    /// Applies a resolved drop target for `pane_id`.
    pub fn apply_drop_target(
        &mut self,
        pane_id: &str,
        target: &DockDropTarget,
        pointer_point: Vec2,
    ) -> bool {
        let targets_center_edge = target.target_pane_id.is_none()
            && matches!(
                target.zone,
                DockDropZone::Left | DockDropZone::Right | DockDropZone::Top | DockDropZone::Bottom
            );
        self.apply_drop_target_inner(pane_id, target, targets_center_edge, pointer_point)
    }

    fn apply_drop_target_inner(
        &mut self,
        pane_id: &str,
        target: &DockDropTarget,
        targets_center_edge: bool,
        pointer_point: Vec2,
    ) -> bool {
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        match target.zone {
            DockDropZone::Float => {
                if !pane.can_float {
                    return false;
                }
                let rect = self
                    .create_float_drop_target(Some(&pane), pointer_point)
                    .preview_rect;
                self.float_pane(pane_id, Some(rect))
            }
            DockDropZone::Tab => {
                let Some(target_id) = target.target_pane_id.as_deref() else {
                    return false;
                };
                self.dock_pane_to(pane_id, DockSide::Center, Some(target_id), 0.5)
            }
            DockDropZone::Left | DockDropZone::Right | DockDropZone::Top | DockDropZone::Bottom => {
                let side = match target.zone {
                    DockDropZone::Left => DockSide::Left,
                    DockDropZone::Right => DockSide::Right,
                    DockDropZone::Top => DockSide::Top,
                    _ => DockSide::Bottom,
                };
                // If dropping on center edge, split the center slot directly.
                if targets_center_edge {
                    if let Some(center_path) = {
                        let mut p = Vec::new();
                        if Self::find_center_path(self.layout.root.as_ref(), &mut p) {
                            Some(p)
                        } else {
                            None
                        }
                    } {
                        self.remove_pane_from_tree_and_floating(pane_id);
                        self.layout.visibility.insert(pane_id.to_owned(), true);
                        self.split_node_with_pane(
                            &center_path,
                            pane_id.to_owned(),
                            side,
                            clamp_ratio(pane.default_ratio),
                        );
                        self.set_active_pane(Some(pane_id));
                        self.capture_remembered_placement(pane_id);
                        return true;
                    }
                }
                self.dock_pane_to(pane_id, side, target.target_pane_id.as_deref(), 0.5)
            }
            DockDropZone::WorkspaceLeft => self.dock_pane_to(
                pane_id,
                DockSide::Left,
                None,
                clamp_ratio(pane.default_ratio),
            ),
            DockDropZone::WorkspaceRight => self.dock_pane_to(
                pane_id,
                DockSide::Right,
                None,
                clamp_ratio(pane.default_ratio),
            ),
            DockDropZone::WorkspaceTop => self.dock_pane_to(
                pane_id,
                DockSide::Top,
                None,
                clamp_ratio(pane.default_ratio),
            ),
            DockDropZone::WorkspaceBottom => self.dock_pane_to(
                pane_id,
                DockSide::Bottom,
                None,
                clamp_ratio(pane.default_ratio),
            ),
            DockDropZone::ExternalZone => {
                let Some(zone) = target.external_zone_id.as_deref() else {
                    return false;
                };
                if zone.trim().is_empty() || !pane.can_dock {
                    return false;
                }
                self.dock_pane_to_external_zone(pane_id, zone)
            }
        }
    }

    /// Begins a pointer interaction; returns hit result.
    pub fn pointer_down(&mut self, point: Vec2) -> DockHit {
        self.drag = DragState::default();
        self.drag.press_point = point;
        self.drag.pointer = point;
        let hit = self.hit_test(point);
        match &hit {
            DockHit::Splitter { index } => {
                if let Some(s) = self.arranged_splitters.get(*index) {
                    self.drag.mode = DragMode::Splitter;
                    self.drag.splitter_index = Some(*index);
                    self.drag.splitter_start_ratio = s.ratio;
                }
            }
            DockHit::FloatingGrip { pane_id, index } => {
                self.bring_floating_to_front(pane_id);
                if let Some(f) = self
                    .arranged_floating
                    .iter()
                    .find(|f| &f.pane_id == pane_id)
                {
                    // refresh state from layout
                    if let Some(fs) = self
                        .layout
                        .floating
                        .iter()
                        .find(|fs| fs.pane_id == *pane_id)
                    {
                        self.drag.float_start_w = fs.width;
                        self.drag.float_start_h = fs.height;
                        self.drag.float_start_x = fs.x;
                        self.drag.float_start_y = fs.y;
                    }
                    let _ = f;
                }
                self.drag.mode = DragMode::FloatingResize;
                self.drag.pane_id = Some(pane_id.clone());
                self.drag.floating_index = Some(*index);
                self.set_active_pane(Some(pane_id));
            }
            DockHit::FloatingTitle { pane_id, .. } => {
                self.bring_floating_to_front(pane_id);
                if let Some(fs) = self
                    .layout
                    .floating
                    .iter()
                    .find(|fs| fs.pane_id == *pane_id)
                {
                    self.drag.float_start_x = fs.x;
                    self.drag.float_start_y = fs.y;
                }
                self.drag.mode = DragMode::FloatingMove;
                self.drag.pane_id = Some(pane_id.clone());
                self.set_active_pane(Some(pane_id));
            }
            DockHit::Tab { pane_id, .. } => {
                if let Some(group) =
                    Self::find_tab_group_containing_mut(self.layout.root.as_mut(), pane_id)
                {
                    group.active_pane_id = Some(pane_id.clone());
                }
                self.set_active_pane(Some(pane_id));
                if let Some(p) = self.pane(pane_id) {
                    if p.can_dock || p.can_float {
                        self.drag.mode = DragMode::HeaderArmed;
                        self.drag.pane_id = Some(pane_id.clone());
                    }
                }
            }
            DockHit::GroupHeader { pane_id, .. } => {
                self.set_active_pane(Some(pane_id));
                if let Some(p) = self.pane(pane_id) {
                    if p.can_dock || p.can_float {
                        self.drag.mode = DragMode::HeaderArmed;
                        self.drag.pane_id = Some(pane_id.clone());
                    }
                }
            }
            DockHit::GroupBody { pane_id, .. } => {
                self.set_active_pane(Some(pane_id));
            }
            DockHit::Center | DockHit::None | DockHit::FloatingBody { .. } => {}
        }
        hit
    }

    /// Updates drag state. Returns current drop target when dragging a pane.
    pub fn pointer_drag(&mut self, point: Vec2) -> Option<DockDropTarget> {
        self.drag.pointer = point;
        match self.drag.mode {
            DragMode::Splitter => {
                let idx = self.drag.splitter_index?;
                let splitter = self.arranged_splitters.get(idx)?.clone();
                let delta = match splitter.orientation {
                    DockSplitOrientation::Horizontal => point.x - self.drag.press_point.x,
                    DockSplitOrientation::Vertical => point.y - self.drag.press_point.y,
                };
                let new_ratio = Self::compute_adjusted_ratio(
                    splitter.available_extent,
                    self.drag.splitter_start_ratio,
                    delta,
                    splitter.first_min,
                    splitter.second_min,
                );
                if (new_ratio - splitter.ratio).abs() > 0.0001 {
                    self.set_split_ratio_at_path(&splitter.path, new_ratio);
                    self.drag.layout_dirty = true;
                }
                None
            }
            DragMode::HeaderArmed => {
                let pane_id = self.drag.pane_id.clone()?;
                if point.distance(self.drag.press_point) >= 6.0 {
                    self.drag.mode = DragMode::DragPane;
                    let mut center_edge = false;
                    let target = self.resolve_drop_target_core(
                        point,
                        Some(&pane_id),
                        true,
                        &mut center_edge,
                    );
                    self.drag.active_drop = target.clone();
                    self.drag.active_drop_targets_center_edge = center_edge;
                    return target;
                }
                None
            }
            DragMode::DragPane => {
                let pane_id = self.drag.pane_id.clone()?;
                let mut center_edge = false;
                let target =
                    self.resolve_drop_target_core(point, Some(&pane_id), true, &mut center_edge);
                self.drag.active_drop = target.clone();
                self.drag.active_drop_targets_center_edge = center_edge;
                target
            }
            DragMode::FloatingMove => {
                let pane_id = self.drag.pane_id.clone()?;
                let delta = point - self.drag.press_point;
                if let Some(fs) = self
                    .layout
                    .floating
                    .iter_mut()
                    .find(|fs| fs.pane_id == pane_id)
                {
                    fs.x = self.drag.float_start_x + delta.x;
                    fs.y = self.drag.float_start_y + delta.y;
                    if let Some(pane) = self.panes.iter().find(|p| p.id == pane_id).cloned() {
                        // clamp with current arranged content
                        let min_w = pane.min_size.x;
                        let min_h = pane.min_size.y + 24.0;
                        if self.arranged_content.width > 0.0 && self.arranged_content.height > 0.0 {
                            let max_w = self.arranged_content.width.max(1.0);
                            let max_h = self.arranged_content.height.max(1.0);
                            fs.width = fs.width.clamp(min_w.min(max_w), max_w);
                            fs.height = fs.height.clamp(min_h.min(max_h), max_h);
                            fs.x = fs.x.clamp(0.0, (max_w - fs.width).max(0.0));
                            fs.y = fs.y.clamp(0.0, (max_h - fs.height).max(0.0));
                        } else {
                            fs.width = fs.width.max(min_w);
                            fs.height = fs.height.max(min_h);
                        }
                    }
                }
                self.drag.layout_dirty = true;
                let pane = self.pane(&pane_id).cloned();
                if pane.as_ref().map(|p| p.can_dock).unwrap_or(false)
                    && point.distance(self.drag.press_point) >= 6.0
                {
                    let mut center_edge = false;
                    let target = self.resolve_drop_target_core(
                        point,
                        Some(&pane_id),
                        false,
                        &mut center_edge,
                    );
                    self.drag.active_drop = target.clone();
                    self.drag.active_drop_targets_center_edge = center_edge;
                    target
                } else {
                    self.drag.active_drop = None;
                    self.drag.active_drop_targets_center_edge = false;
                    None
                }
            }
            DragMode::FloatingResize => {
                let pane_id = self.drag.pane_id.clone()?;
                let delta = point - self.drag.press_point;
                if let Some(fs) = self
                    .layout
                    .floating
                    .iter_mut()
                    .find(|fs| fs.pane_id == pane_id)
                {
                    let pane = self.panes.iter().find(|p| p.id == pane_id).cloned();
                    let min_w = pane.as_ref().map(|p| p.min_size.x).unwrap_or(100.0);
                    let min_h = pane.as_ref().map(|p| p.min_size.y + 24.0).unwrap_or(60.0);
                    let mut new_w = (self.drag.float_start_w + delta.x).max(min_w);
                    // The grip is the bottom right corner and the top left stays where it is.
                    let mut new_h = (self.drag.float_start_h + delta.y).max(min_h);
                    if self.arranged_content.width > 0.0 {
                        new_w = new_w.min(
                            (self.arranged_content.width - self.drag.float_start_x).max(min_w),
                        );
                    }
                    if self.arranged_content.height > 0.0 {
                        new_h = new_h.min(
                            (self.arranged_content.height - self.drag.float_start_y).max(min_h),
                        );
                    }
                    fs.width = new_w;
                    fs.height = new_h;
                }
                self.drag.layout_dirty = true;
                None
            }
            DragMode::None => None,
        }
    }

    /// Completes a drag operation. Returns true if layout changed.
    pub fn pointer_up(&mut self, point: Vec2) -> bool {
        self.drag.pointer = point;
        let mut changed = false;
        match self.drag.mode {
            DragMode::Splitter => {
                changed = self.drag.layout_dirty;
            }
            DragMode::DragPane => {
                let pane_id = self.drag.pane_id.clone();
                let target = self.drag.active_drop.clone();
                let center_edge = self.drag.active_drop_targets_center_edge;
                if let (Some(pane_id), Some(target)) = (pane_id, target) {
                    changed =
                        self.apply_drop_target_inner(&pane_id, &target, center_edge, point);
                }
            }
            DragMode::FloatingMove => {
                if let Some(target) = self.drag.active_drop.clone() {
                    if target.zone != DockDropZone::Float {
                        let center_edge = self.drag.active_drop_targets_center_edge;
                        if let Some(pane_id) = self.drag.pane_id.clone() {
                            changed = self.apply_drop_target_inner(
                                &pane_id,
                                &target,
                                center_edge,
                                point,
                            );
                        }
                    } else {
                        if let Some(pane_id) = self.drag.pane_id.clone() {
                            self.capture_remembered_placement(&pane_id);
                        }
                        changed = self.drag.layout_dirty;
                    }
                } else {
                    if let Some(pane_id) = self.drag.pane_id.clone() {
                        self.capture_remembered_placement(&pane_id);
                    }
                    changed = self.drag.layout_dirty;
                }
            }
            DragMode::FloatingResize => {
                if let Some(pane_id) = self.drag.pane_id.clone() {
                    self.capture_remembered_placement(&pane_id);
                }
                changed = self.drag.layout_dirty;
            }
            DragMode::HeaderArmed | DragMode::None => {}
        }
        self.drag = DragState::default();
        changed
    }

    /// Cancels active drag.
    pub fn cancel_drag(&mut self) {
        self.drag = DragState::default();
    }

    fn set_split_ratio_at_path(&mut self, path: &[u8], ratio: f32) {
        let Some(root) = self.layout.root.as_mut() else {
            return;
        };
        let node = Self::node_at_path_mut(root, path);
        if let DockLayoutNode::Split(split) = node {
            split.ratio = ratio;
        }
    }

    fn compute_adjusted_ratio(
        usable: f32,
        start_ratio: f32,
        delta: f32,
        first_min: f32,
        second_min: f32,
    ) -> f32 {
        if usable <= 0.0 {
            return clamp_ratio(start_ratio);
        }
        let start_extent = Self::resolve_split_extent(usable, start_ratio, first_min, second_min);
        let mut target_extent = start_extent + delta;
        if first_min + second_min <= usable {
            target_extent = target_extent.clamp(first_min, usable - second_min);
        } else {
            target_extent = target_extent.clamp(usable * 0.1, usable * 0.9);
        }
        (target_extent / usable).clamp(0.05, 0.95)
    }
}

impl DockWorkspace {
    /// Attaches or updates a shell-placed external dock zone (C# `DockWorkspace.AttachZone`).
    pub fn attach_zone(&mut self, zone: DockExternalZone) {
        if zone.zone_id.trim().is_empty() {
            return;
        }
        if let Some(existing) = self
            .attached_zones
            .iter_mut()
            .find(|z| z.zone_id == zone.zone_id)
        {
            *existing = zone;
        } else {
            self.attached_zones.push(zone);
        }
    }

    /// Removes an attached external dock zone by id (C# `DockWorkspace.DetachZone`).
    pub fn detach_zone(&mut self, zone_id: &str) -> bool {
        let before = self.attached_zones.len();
        self.attached_zones.retain(|z| z.zone_id != zone_id);
        self.attached_zones.len() != before
    }

    /// Returns an attached external dock zone by id (C# `DockWorkspace.GetAttachedZone`).
    pub fn attached_zone(&self, zone_id: &str) -> Option<&DockExternalZone> {
        self.attached_zones.iter().find(|z| z.zone_id == zone_id)
    }

    /// Returns all currently attached external dock zones.
    pub fn attached_zones(&self) -> &[DockExternalZone] {
        &self.attached_zones
    }

    /// Returns the topmost attached external dock zone containing `point`, if any.
    pub fn external_zone_at(&self, point: Vec2) -> Option<&DockExternalZone> {
        self.attached_zones
            .iter()
            .rev()
            .find(|z| z.bounds.width > 0.0 && z.bounds.height > 0.0 && z.bounds.contains(point))
    }

    /// Returns the currently active drag drop target, if a drag is in progress.
    pub fn active_drop_target(&self) -> Option<&DockDropTarget> {
        self.drag.active_drop.as_ref()
    }

    /// Returns the id of the pane currently being dragged, if any.
    pub fn dragging_pane_id(&self) -> Option<&str> {
        if self.drag.mode == DragMode::DragPane || self.drag.mode == DragMode::FloatingMove {
            self.drag.pane_id.as_deref()
        } else {
            None
        }
    }

    /// Returns true while a pane drag (same-host or external) is active.
    pub fn is_dragging_pane(&self) -> bool {
        self.drag.mode == DragMode::DragPane
    }

    /// Returns true while a dock splitter drag is active.
    pub fn is_dragging_splitter(&self) -> bool {
        self.drag.mode == DragMode::Splitter
    }

    /// Returns the index of the splitter currently being dragged, if any.
    pub fn dragging_splitter_index(&self) -> Option<usize> {
        if self.drag.mode == DragMode::Splitter {
            self.drag.splitter_index
        } else {
            None
        }
    }

    /// Begins dragging `pane_id` from an external host region into this workspace or another
    /// external zone (C# `DockWorkspace.BeginExternalPaneDrag`).
    pub fn begin_external_pane_drag(&mut self, pane_id: &str, pointer: Vec2) -> bool {
        if pane_id.trim().is_empty() || !self.pane_map.contains_key(pane_id) {
            return false;
        }
        self.drag = DragState::default();
        self.drag.mode = DragMode::DragPane;
        self.drag.pane_id = Some(pane_id.to_owned());
        self.drag.press_point = pointer;
        self.drag.pointer = pointer;
        let mut center_edge = false;
        let target = self.resolve_drop_target_core(pointer, Some(pane_id), true, &mut center_edge);
        self.drag.active_drop = target;
        self.drag.active_drop_targets_center_edge = center_edge;
        true
    }

    /// Updates the live drop preview target while dragging an externally hosted pane
    /// (C# `DockWorkspace.UpdateExternalPaneDrag`).
    pub fn update_external_pane_drag(&mut self, pointer: Vec2) -> Option<DockDropTarget> {
        if self.drag.mode != DragMode::DragPane {
            return None;
        }
        let pane_id = self.drag.pane_id.clone()?;
        self.drag.pointer = pointer;
        let mut center_edge = false;
        let target = self.resolve_drop_target_core(pointer, Some(&pane_id), true, &mut center_edge);
        self.drag.active_drop = target.clone();
        self.drag.active_drop_targets_center_edge = center_edge;
        target
    }

    /// Completes an external pane drag at `pointer` and returns true if the pane was moved or
    /// floated (C# `DockWorkspace.EndExternalPaneDrag`).
    ///
    /// Dropping a pane back into the external zone it already occupies returns `false` without
    /// mutating layout state.
    pub fn end_external_pane_drag(&mut self, pointer: Vec2) -> bool {
        if self.drag.mode != DragMode::DragPane || self.drag.pane_id.is_none() {
            self.drag = DragState::default();
            return false;
        }
        self.drag.pointer = pointer;
        let pane_id = self.drag.pane_id.clone().unwrap_or_default();
        let mut center_edge = false;
        let target = self.resolve_drop_target_core(pointer, Some(&pane_id), true, &mut center_edge);
        self.drag = DragState::default();

        let Some(resolved) = target else {
            return false;
        };
        if resolved.zone == DockDropZone::ExternalZone {
            if let Some(target_zone_id) = resolved
                .external_zone_id
                .as_deref()
                .filter(|z| !z.trim().is_empty())
            {
                if self
                    .layout
                    .external_zones
                    .get(&pane_id)
                    .is_some_and(|current| current == target_zone_id)
                {
                    return false;
                }
            }
        }
        self.apply_drop_target_inner(&pane_id, &resolved, center_edge, pointer)
    }

    /// Cancels an active external pane drag without modifying layout
    /// (C# `DockWorkspace.CancelExternalPaneDrag`).
    pub fn cancel_external_pane_drag(&mut self) {
        self.drag = DragState::default();
    }

    /// Returns whether a pane is currently hosted in an external zone.
    pub fn is_externally_docked(&self, pane_id: &str) -> bool {
        self.layout.external_zones.contains_key(pane_id)
    }

    /// Returns the external zone id for a pane, if any.
    pub fn external_zone(&self, pane_id: &str) -> Option<&str> {
        self.layout.external_zones.get(pane_id).map(String::as_str)
    }

    /// Moves a pane into an external zone (state-only; UI host owns actual component transfer).
    pub fn dock_pane_to_external_zone(&mut self, pane_id: &str, zone_id: &str) -> bool {
        if pane_id.trim().is_empty() || zone_id.trim().is_empty() {
            return false;
        }
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        if !pane.can_dock {
            return false;
        }
        if self
            .layout
            .external_zones
            .get(pane_id)
            .is_some_and(|z| z == zone_id)
        {
            self.layout.visibility.insert(pane_id.to_owned(), true);
            self.set_active_pane(Some(pane_id));
            return true;
        }
        self.remove_pane_from_tree_and_floating(pane_id);
        self.layout
            .external_zones
            .insert(pane_id.to_owned(), zone_id.to_owned());
        self.layout.visibility.insert(pane_id.to_owned(), true);
        self.set_active_pane(Some(pane_id));
        self.capture_remembered_placement(pane_id);
        true
    }

    /// Releases an external pane back into the workspace using remembered/default placement.
    pub fn release_external_pane(&mut self, pane_id: &str) -> bool {
        let Some(pane) = self.pane(pane_id).cloned() else {
            return false;
        };
        if !self.layout.external_zones.contains_key(pane_id) {
            return false;
        }
        self.layout.external_zones.remove(pane_id);
        self.layout.visibility.insert(pane_id.to_owned(), true);
        if !self.is_pane_in_layout(pane_id) {
            self.restore_pane_from_placement(&pane);
        }
        self.set_active_pane(Some(pane_id));
        self.capture_remembered_placement(pane_id);
        true
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::*;

    #[test]
    fn reveal_changes_slot_and_preserves_settled_placement() {
        let mut workspace = DockWorkspace::new();
        workspace.set_has_center_slot(true);
        workspace.register_pane(DockPane::new("tools")).unwrap();
        let bounds = Rect::new(0.0, 0.0, 1000.0, 600.0);
        workspace.arrange(bounds, 24.0, 8.0);
        let placement = workspace.layout_state().clone();
        let extent = workspace.arranged_groups().iter()
            .find(|g| g.active_pane_id.as_deref() == Some("tools")).unwrap().rect.width;

        workspace.arrange_with_reveals(bounds, 24.0, 8.0, |id| {
            (id == "tools").then_some((0.25, extent))
        });
        let center = workspace.arranged_center().unwrap();
        assert_eq!(center.x, (extent * 0.25).round() + 2.0);
        assert_eq!(center.right(), bounds.right());
        assert!(workspace.arranged_splitters().is_empty());
        assert_eq!(workspace.layout_state(), &placement);

        workspace.arrange_with_reveals(bounds, 24.0, 8.0, |_| Some((0.0, extent)));
        assert_eq!(workspace.arranged_center(), Some(bounds));
        assert!(workspace.arranged_groups().iter().all(|g| g.is_center_slot));
    }
}

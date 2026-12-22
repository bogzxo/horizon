//! Interactive UI design tools: [`ArrangeOverlay`], [`DrawingPanel`], selection/handles,
//! snap/alignment guides, multi-selection transforms, keyboard nudge, and undo history.

pub mod arrange;
pub mod drawing;
pub mod guides;
pub mod history;
pub mod overlay;

pub use arrange::{ArrangeAction, ArrangeOverlay, ResizeEdges};
pub use drawing::{DrawingPanel, DrawingPointer, DrawingPointerKind, DrawingShape};
pub use guides::{
    GuideAxis, GuideKind, SnapConfig, SnapGuide, SnapOutcome, compute_move_snap,
    compute_resize_snap, paint_snap_guides,
};
pub use history::{StyleSnapshot, TransformEdit, TransformHistory, WidgetTransformEntry};
pub use overlay::{
    DesignAction, DesignOverlay, DesignOverlayOptions, DesignSnapshot, LayoutOverlayOptions,
    SnapshotNode, paint_layout_overlay, paint_selection_highlight,
};

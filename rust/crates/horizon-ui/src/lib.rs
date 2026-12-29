//! Horizon.UI for Rust: a retained widget tree drawn through the 2D WebGPU canvas.
//!
//! [`Ui`] owns the widgets, lays them out with `horizon_layout`, routes input to them and paints them; a widget
//! implements [`Widget`] and talks to the `Ui` through [`EventCtx`] and [`Paint`]. Most programs start with
//! `use horizon_ui::prelude::*;`, which names the runtime, the layout types and the controls of Horizon.UI.
//!
//! Where things are:
//!
//! - **Runtime**: [`runtime`] (the tree, focus, capture), [`widget`] (the widget contract), [`navigation`] (keyboard
//!   and gamepad focus), [`compositor`] (modules and windows over a `Ui`), [`layout_script`] (`.hor` layout files).
//! - **Controls**: [`controls`], [`choices`] and [`lists`] (lists, tables, tabs, dropdowns), [`chat`], [`menus`], [`dialogs`],
//!   [`pickers`], [`forms`], [`settings`], [`display`], [`formulas`], [`log_view`], [`time_graph`], [`motion`], [`notices`] and [`code_preview`].
//! - **Containers**: [`panels`] (panels, windows, tab panels, scrolling), [`containers`], [`dock_widget`].
//! - **Editors**: [`editor`] and its services ([`editor_services`], [`snippets`], [`multibuffer`], [`rich_text`]),
//!   [`tree`] and [`tree_widget`], [`terminal_widget`], [`file_browser`], [`keyboard`] (the on-screen keyboard).
//! - **Platform and tooling**: [`platform`] (the system's appearance and native or browser dialogs) and [`tooling`]
//!   (language servers and debuggers behind the editor).
//! - **Over a scene**: `overlay` (handles, shapes, snapping and what a drag shows), behind the feature `tool-controls`.
//! - **For screen readers and tests**: [`accessibility`] (what each control is, is called and holds).
//! - **Look**: [`theme`], [`look`] (sizes, icons and the drawing of the controls), [`skin`], [`draw_list`], [`design`] (the interactive design tools) and [`diagnostics`].

pub mod accessibility;
pub mod app_icon;
pub mod at_rest;
#[cfg(feature = "tool-controls")]
pub mod chat;
pub mod choices;
pub mod code_preview;
pub mod commands;
pub mod theme;
pub mod tree;
pub mod units;

pub mod compositor;
pub mod draw_list;
pub mod navigation;
pub mod runtime;
mod scratch;
pub mod tip;
pub mod visual;
pub mod widget;

pub mod controls;
pub mod costs;
pub mod dialogs;
pub mod display;
pub mod dock_widget;
pub mod editor;
pub mod floating_card;
pub mod floating_window;
pub mod layout_script;
pub mod lists;
pub mod localization;
pub mod log_view;
pub mod look;
pub mod menus;
pub mod motion;
pub mod palette;
pub mod pane;
pub mod panels;
#[cfg(feature = "tool-controls")]
pub mod terminal_tabs;
pub mod terminal_widget;
pub mod tree_widget;
#[cfg(feature = "tool-controls")]
pub mod workbench;

pub mod containers;
pub mod design;
pub mod diagnostics;
pub mod editor_services;
pub mod file_browser;
mod empty_state;
pub mod forms;
pub mod formulas;
pub mod fuzzy;
pub mod image_view;
pub mod keyboard;
pub mod multibuffer;
pub mod new_project;
pub mod notices;
pub mod pickers;
pub mod platform;
pub mod prelude;
pub mod publish;
pub mod recalled;
pub mod rich_text;
pub mod settings;
pub mod shortcuts;
pub mod skin;
pub mod snippets;
pub mod steps_card;
pub mod time_graph;
pub mod tooling;
#[cfg(feature = "tool-controls")]
pub mod board;
#[cfg(feature = "tool-controls")]
pub mod details;
#[cfg(feature = "tool-controls")]
pub mod compare;
#[cfg(feature = "tool-controls")]
pub mod image_tools;
#[cfg(feature = "tool-controls")]
pub mod merge;
#[cfg(feature = "tool-controls")]
pub mod over_code;
#[cfg(feature = "tool-controls")]
pub mod overlay;
#[cfg(feature = "tool-controls")]
pub mod region_map;
#[cfg(feature = "tool-controls")]
pub mod sprite_sheet;
#[cfg(feature = "tool-controls")]
pub mod time_lanes;
#[cfg(feature = "tool-controls")]
pub mod value_tip;
#[cfg(feature = "tool-controls")]
pub mod start_page;
#[cfg(feature = "tool-controls")]
pub mod view;
#[cfg(feature = "tool-controls")]
pub mod view_axes;

pub use choices::{SegmentedControl, SegmentedItem};
pub use controls::{Button, Keycap, ListRow};
pub use floating_card::FloatingCard;
pub use floating_window::{FloatingWindow, FooterButton, WindowSize, WindowStack};
pub use look::Variant;
pub use editor::{ExecutionMarkerKind, InlineLineValue, LineHeat};
pub use motion::{
    MotionTokens, Presence, ScrollEase, SmoothScroll, cubic_bezier, ease_enter, ease_exit,
    ease_standard,
};
pub use navigation::{FocusNavigator, NavAction, NavDirection};
pub use empty_state::EmptyState;
#[cfg(feature = "formulas")]
pub use formulas::{Formula, FormulaView};
pub use steps_card::{Step, StepsCard};
pub use rich_text::{MarkdownBlock, MarkdownDoc, MarkdownView};
pub use runtime::{Keys, RESIZE_ENDED, RESIZED, Ui, WidgetId};
pub use theme::{Elevation, QuietChrome, Theme};
pub use visual::{
    HoverEffect, Intro, ResizeEdges, SlideDirection, Visual, VisualValue, easing_from_name,
};
pub use menus::ContextMenuEntry;
pub use widget::{
    Action, Appearance, Cursor, EventCtx, Paint, Presentation, SurfaceContext,
    TickCtx, Widget,
};

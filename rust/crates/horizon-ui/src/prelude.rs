//! The Horizon.UI names a program reaches for first, in one `use`:
//!
//! ```ignore
//! use horizon_ui::prelude::*;
//!
//! let mut ui = Ui::new();
//! let panel = ui.add(Panel::new());
//! let hello = ui.add_child(panel, Button::new("Hello"));
//! ```
//!
//! It holds the runtime ([`Ui`], [`Widget`] and the context types a widget is written against), the layout types
//! a widget is styled with, the controls, containers, lists, menus, dialogs and editors of Horizon.UI, and the
//! few math, colour and input types they take. Names that only a few programs need (the terminal's cell grid, the
//! settings sources, the design tools) stay in their modules, where `horizon_ui::<module>::...` finds them.
//!
//! The C# names are kept next to the Rust ones: `NumberBox` is [`NumericBox`] and `ToggleButton` is [`Toggle`].

// ---- the runtime ------------------------------------------------------------------------------------------------
pub use crate::navigation::{FocusNavigator, NavAction, NavDirection};
pub use crate::theme::Theme;
pub use crate::visual::{HoverEffect, Intro, ResizeEdges, SlideDirection, Visual, VisualValue};
pub use crate::{Action, Appearance, Cursor, EventCtx, Paint, TickCtx, Ui, Widget, WidgetId};

// ---- what a widget is styled and painted with --------------------------------------------------------------------
pub use glam::Vec2;
pub use horizon_core::{Color, Insets, Origin, Rect};
pub use horizon_graphics::{Canvas, Font};
pub use horizon_input::{Event, InputEvent, InputState, Key, MouseButton};
pub use horizon_layout::{Direction, Fill, Layout, Style};

// ---- controls ---------------------------------------------------------------------------------------------------
pub use crate::controls::{
    Breadcrumbs, Button, CheckBox, Label, NumericBox, ProgressBar, RadioButton, Slider, Spacer, TextBox, Toggle, Tool,
    Toolbar,
};
pub use crate::controls::{NumericBox as NumberBox, Toggle as ToggleButton};

// ---- choices: lists, tables, tabs, dropdowns ---------------------------------------------------------------------
pub use crate::choices::{
    Column, Dropdown, ListBox, SelectionMode, SortDirection, TabStrip, Table,
};
pub use crate::lists::{
    StringDropdown, StringListBox, StringTabStrip, StringTable, dropdown_strings, list_box_strings,
};
pub use crate::pickers::{ArtPicker, RenderScalePicker, Selector, SkinPicker};

// ---- containers and window chrome -------------------------------------------------------------------------------
pub use crate::containers::{Group, SplitAxis, Splitter, grid_container, group, hstack, vstack};
pub use crate::panels::{
    Collapsible, Divider, Orientation, Panel, ScrollPanel, StatusBar, StatusItem, StatusSlot,
    TabPanel, TitleBar, WindowPanel, window_action,
};

// ---- menus, dialogs, forms ---------------------------------------------------------------------------------------
pub use crate::dialogs::{
    ColorPicker, ColorPickerDialog, Dialog, DialogChoice, DialogMode, DialogOutcome, FileChooser,
    FileOutcome, OptionPicker, Scrim,
};
pub use crate::forms::{FormField, FormKind, FormPanel, FormValue};
pub use crate::menus::{ContextMenu, MenuBar};
pub use crate::palette::{CommandPalette, PaletteRow};
pub use crate::settings::{SettingsEvent, SettingsPage, SettingsWindow, UiSetting};

// ---- display ----------------------------------------------------------------------------------------------------
pub use crate::display::{
    Badge, Chip, Graph, Icon, Meter, Notice, Readout, SegmentBar, Sparkline, Spinner, SpinnerStyle, Viewport,
};
pub use crate::image_view::{ImageFit, ImageView};
pub use crate::rich_text::RichText;

// ---- editors, trees, docking, terminal ----------------------------------------------------------------------------
pub use crate::dock_widget::DockHost;
pub use crate::editor::CodeEditor;
pub use crate::keyboard::OnScreenKeyboard;
pub use crate::terminal_widget::TerminalWidget;
pub use crate::tree::{TreeNode, TreeNodeId, TreeView};
pub use crate::tree_widget::TreeWidget;

// ---- the compositor and layout files -----------------------------------------------------------------------------
pub use crate::compositor::{UiCompositor, UiModule};
pub use crate::layout_script::UiLayout;

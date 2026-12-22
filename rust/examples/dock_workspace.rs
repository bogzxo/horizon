//! Horizon 2D Interactive Dock Workspace.
//!
//! Real Horizon desktop window hosting live `TreeWidget` (Explorer) and
//! `CodeEditor` (Editor) plus an Inspector pane inside a resizable `DockHost`
//! workspace, with split/tab/float/drag/redock interaction and JSON layout
//! save/restore.

#[path = "dock_workspace/panes.rs"]
mod panes;

use std::collections::HashMap;

use horizon::docking::{DockPane, DockSide};
use horizon::layout::{Direction, Fill, Layout, Style};
use horizon::popouts::{PopoutNotice, PopoutRunner, supports_os_popouts};
use horizon::prelude::*;
use horizon::secondary::SecondaryWindowQueue;
use horizon::syntax::Language;
use horizon::ui::controls::Label;
use horizon::ui::dock_widget::{DockHost, DockPaneView};
use horizon::ui::editor::CodeEditor;
use horizon::ui::menus::MenuBar;
use horizon::ui::panels::{Panel, StatusBar, TitleBar, window_action};
use horizon::ui::tree::TreeNodeId;
use horizon::ui::{Action, Theme, Ui, WidgetId};
use panes::{build_code_editor, build_explorer_tree, sync_inspector_labels};

const TITLE_BAR_H: f32 = 38.0;
const STATUS_BAR_H: f32 = 26.0;

const CMD_SAVE_LAYOUT: u64 = 1001;
const CMD_RESTORE_LAYOUT: u64 = 1002;
const CMD_RESET_LAYOUT: u64 = 1003;
const CMD_QUIT: u64 = 1004;
const CMD_TOGGLE_TREE: u64 = 2001;
const CMD_TOGGLE_INSPECTOR: u64 = 2002;
const CMD_POPOUT_ACTIVE: u64 = 2003;
const CMD_REDOCK_POPOUTS: u64 = 2004;
const CMD_THEME_DARK: u64 = 3001;
const CMD_THEME_LIGHT: u64 = 3002;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum WorkspaceTheme {
    #[default]
    Dark,
    Light,
}

impl WorkspaceTheme {
    #[cfg(not(target_arch = "wasm32"))]
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }

    fn theme(self) -> Theme {
        match self {
            Self::Dark => Theme::dark(),
            Self::Light => Theme::light(),
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

// The editor itself fills the centre. A separate reserved centre slot
// would leave an empty surface and tab the editor into the Explorer pane.
fn arrange_workspace(dock: &DockHost) {
    dock.dock_to("editor", DockSide::Center, None, 0.5);
    dock.dock_to("tree", DockSide::Left, None, 0.24);
    dock.dock_to("inspector", DockSide::Bottom, Some("editor"), 0.26);
}

struct Controls {
    title_bar: WidgetId,
    menu_bar: WidgetId,
    dock_host: WidgetId,
    status_bar: WidgetId,
    tree_widget: WidgetId,
    editor_widget: WidgetId,
    inspector_file_label: WidgetId,
    inspector_layout_label: WidgetId,
}

struct StatusSlots {
    active_file: usize,
    layout_state: usize,
    theme_slot: usize,
}

struct DockDemoScene {
    ui: Ui,
    controls: Option<Controls>,
    status: StatusSlots,
    theme_kind: WorkspaceTheme,
    quit_after: f32,
    elapsed: f32,
    last_viewport: Vec2,
    saved_layout: Option<String>,
    node_files: HashMap<TreeNodeId, (&'static str, &'static str)>,
    current_file: &'static str,
    tree_visible: bool,
    inspector_visible: bool,
    popouts: PopoutRunner,
    secondary_queue: Option<SecondaryWindowQueue>,
}

impl DockDemoScene {
    fn new(theme_kind: WorkspaceTheme, quit_after: f32) -> Self {
        Self {
            ui: Ui::new(),
            controls: None,
            status: StatusSlots {
                active_file: 0,
                layout_state: 1,
                theme_slot: 2,
            },
            theme_kind,
            quit_after,
            elapsed: 0.0,
            last_viewport: Vec2::ZERO,
            saved_layout: None,
            node_files: HashMap::new(),
            current_file: "src/main.rs",
            tree_visible: true,
            inspector_visible: true,
            popouts: PopoutRunner::new(),
            secondary_queue: None,
        }
    }

    fn c(&self) -> &Controls {
        self.controls.as_ref().expect("scene initialized")
    }

    fn build_ui(&mut self) {
        let theme = self.theme_kind.theme();
        self.ui.theme = theme;

        let mut title = TitleBar::new("Horizon Dock Workspace").with_icon("layout");
        title.height = TITLE_BAR_H;
        let title_bar = self.ui.add(title);
        self.ui.set_style(
            title_bar,
            Style {
                size: vec2(0.0, TITLE_BAR_H),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                fill: Fill::Horizontal,
                ..Default::default()
            },
        );

        let mut menu_bar = MenuBar::new();
        let ws_idx = menu_bar.add_menu_title("Workspace");
        menu_bar.add_item_action(ws_idx, "Save Layout", CMD_SAVE_LAYOUT, "Ctrl+S");
        menu_bar.add_item_action(ws_idx, "Restore Layout", CMD_RESTORE_LAYOUT, "Ctrl+L");
        menu_bar.add_item_action(ws_idx, "Reset Layout", CMD_RESET_LAYOUT, "Ctrl+R");
        menu_bar.add_separator(ws_idx);
        menu_bar.add_item_action(ws_idx, "Quit", CMD_QUIT, "Alt+F4");

        let view_idx = menu_bar.add_menu_title("View");
        menu_bar.add_check_item(view_idx, "Explorer Pane", CMD_TOGGLE_TREE, true, "");
        menu_bar.add_check_item(view_idx, "Inspector Pane", CMD_TOGGLE_INSPECTOR, true, "");
        menu_bar.add_separator(view_idx);
        menu_bar.add_item_action(
            view_idx,
            "Popout Focused Pane",
            CMD_POPOUT_ACTIVE,
            "Ctrl+Shift+P",
        );
        menu_bar.add_item_action(view_idx, "Redock All Popouts", CMD_REDOCK_POPOUTS, "");

        let th_idx = menu_bar.add_menu_title("Theme");
        menu_bar.add_check_item(
            th_idx,
            "Dark",
            CMD_THEME_DARK,
            self.theme_kind == WorkspaceTheme::Dark,
            "",
        );
        menu_bar.add_check_item(
            th_idx,
            "Light",
            CMD_THEME_LIGHT,
            self.theme_kind == WorkspaceTheme::Light,
            "",
        );

        let menu_bar_id = self.ui.add(menu_bar);
        self.ui.set_z(menu_bar_id, 20);
        self.ui.set_style(
            menu_bar_id,
            Style {
                position: vec2(226.0, 5.0),
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                ..Default::default()
            },
        );

        let mut dock = DockHost::new();

        dock.register_pane(DockPane::new("tree"), DockPaneView::new("tree", "Explorer"))
            .expect("register explorer pane");
        dock.register_pane(
            DockPane::new("editor"),
            DockPaneView::new("editor", "Editor"),
        )
        .expect("register editor pane");
        dock.register_pane(
            DockPane::new("inspector"),
            DockPaneView::new("inspector", "Inspector"),
        )
        .expect("register inspector pane");

        let (tree_widget_val, node_files) = build_explorer_tree();
        self.node_files = node_files;
        let initial_code = self
            .node_files
            .values()
            .find(|(path, _)| *path == self.current_file)
            .map_or("", |(_, src)| *src);

        let tree_widget = {
            let tree_ui = dock.pane_ui_mut("tree");
            tree_ui.theme = theme;
            let id = tree_ui.add(tree_widget_val);
            tree_ui.set_style(
                id,
                Style {
                    fill: Fill::Both,
                    ..Default::default()
                },
            );
            id
        };

        let editor_widget = {
            let editor_ui = dock.pane_ui_mut("editor");
            editor_ui.theme = theme;
            let id = editor_ui.add(build_code_editor(initial_code));
            editor_ui.set_style(
                id,
                Style {
                    fill: Fill::Both,
                    ..Default::default()
                },
            );
            id
        };

        let (inspector_file_label, inspector_layout_label) = {
            let insp_ui = dock.pane_ui_mut("inspector");
            insp_ui.theme = theme;
            let root = insp_ui.add(Panel::new());
            insp_ui.set_style(
                root,
                Style {
                    fill: Fill::Both,
                    padding: Insets::all(12.0),
                    layout: Layout::Stack {
                        direction: Direction::Vertical,
                        spacing: 6.0,
                        stretch: false,
                    },
                    ..Default::default()
                },
            );
            let mut heading = Label::new("Dock Workspace Inspector");
            heading.size = 14.0;
            let _ = insp_ui.add_child(root, heading);

            let mut file_lbl = Label::new(format!("Active file: {}", self.current_file));
            file_lbl.size = 13.0;
            let file_id = insp_ui.add_child(root, file_lbl);

            let mut layout_lbl = Label::new(
                "Layout: Default (Drag pane tabs to redock or float, drag splitters to resize)",
            );
            layout_lbl.size = 12.0;
            layout_lbl.color = Some(theme.muted);
            let layout_id = insp_ui.add_child(root, layout_lbl);
            (file_id, layout_id)
        };

        arrange_workspace(&dock);

        let dock_host = self.ui.add(dock);
        self.ui.set_style(
            dock_host,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(0.0, TITLE_BAR_H),
                fill: Fill::Both,
                ..Default::default()
            },
        );

        let mut status_bar_widget = StatusBar::new();
        let active_slot = status_bar_widget.add(format!("File: {}", self.current_file), false);
        let layout_slot = status_bar_widget.add("Layout: Default", false);
        let theme_slot = status_bar_widget.add(format!("Theme: {}", self.theme_kind.label()), true);
        self.status = StatusSlots {
            active_file: active_slot,
            layout_state: layout_slot,
            theme_slot,
        };
        let status_bar = self.ui.add(status_bar_widget);
        self.ui.set_style(
            status_bar,
            Style {
                size: vec2(0.0, STATUS_BAR_H),
                anchor: Origin::BottomLeft,
                pivot: Some(Origin::BottomLeft),
                fill: Fill::Horizontal,
                ..Default::default()
            },
        );

        self.controls = Some(Controls {
            title_bar,
            menu_bar: menu_bar_id,
            dock_host,
            status_bar,
            tree_widget,
            editor_widget,
            inspector_file_label,
            inspector_layout_label,
        });
    }

    fn fit_layout(&mut self, viewport: Rect) {
        let size = viewport.size();
        if size.x <= 0.0 || size.y <= 0.0 || (size - self.last_viewport).length_squared() < 0.25 {
            return;
        }
        self.last_viewport = size;
        let dock_host = self.c().dock_host;
        let dock_h = (size.y - TITLE_BAR_H - STATUS_BAR_H).max(160.0);
        if let Some(st) = self.ui.style_mut(dock_host) {
            st.position = vec2(0.0, TITLE_BAR_H);
            st.size = vec2(size.x, dock_h);
        }
    }

    fn open_node_in_editor(&mut self, node_id: TreeNodeId) {
        let Some(&(path, code)) = self.node_files.get(&node_id) else {
            return;
        };
        self.current_file = path;
        let theme = self.theme_kind.theme();
        let dock_id = self.c().dock_host;
        let editor_id = self.c().editor_widget;
        let file_lbl = self.c().inspector_file_label;
        let layout_lbl = self.c().inspector_layout_label;
        let status_bar = self.c().status_bar;
        let layout_msg = if self.saved_layout.is_some() {
            "Layout: Snapshot stored (Ctrl+L to restore)"
        } else {
            "Layout: Default (Ctrl+S to save)"
        };

        if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            let lang = if path.ends_with(".rs") {
                Language::Rust
            } else {
                Language::Markdown
            };
            self.popouts.with_pane_ui(
                dock,
                self.secondary_queue.as_ref(),
                "editor",
                move |editor_ui| {
                    if let Some(ed) = editor_ui.get_mut::<CodeEditor>(editor_id) {
                        ed.set_text(code);
                        ed.set_language(lang);
                    }
                },
            );
            self.popouts.with_pane_ui(
                dock,
                self.secondary_queue.as_ref(),
                "inspector",
                move |insp_ui| {
                    sync_inspector_labels(insp_ui, file_lbl, layout_lbl, path, layout_msg, theme);
                },
            );
        }
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            bar.set_text(self.status.active_file, format!("File: {path}"));
        }
    }

    fn set_layout_status(&mut self, msg: &str) {
        let theme = self.theme_kind.theme();
        let dock_id = self.c().dock_host;
        let file_lbl = self.c().inspector_file_label;
        let layout_lbl = self.c().inspector_layout_label;
        let status_bar = self.c().status_bar;
        let active_file = self.current_file;
        let owned_msg = msg.to_string();

        if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            let msg_copy = owned_msg.clone();
            self.popouts.with_pane_ui(
                dock,
                self.secondary_queue.as_ref(),
                "inspector",
                move |insp_ui| {
                    sync_inspector_labels(
                        insp_ui,
                        file_lbl,
                        layout_lbl,
                        active_file,
                        &msg_copy,
                        theme,
                    );
                },
            );
        }
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            bar.set_text(self.status.layout_state, owned_msg);
        }
    }

    fn apply_theme(&mut self, kind: WorkspaceTheme) {
        self.theme_kind = kind;
        let theme = kind.theme();
        self.ui.theme = theme;
        let dock_id = self.c().dock_host;
        let menu_bar = self.c().menu_bar;
        let status_bar = self.c().status_bar;
        let file_lbl = self.c().inspector_file_label;
        let layout_lbl = self.c().inspector_layout_label;
        let active_file = self.current_file;

        if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            self.popouts.set_theme(
                dock,
                self.secondary_queue.as_ref(),
                &["tree", "editor", "inspector"],
                theme,
            );
            self.popouts.with_pane_ui(
                dock,
                self.secondary_queue.as_ref(),
                "inspector",
                move |insp_ui| {
                    sync_inspector_labels(
                        insp_ui,
                        file_lbl,
                        layout_lbl,
                        active_file,
                        "Theme updated",
                        theme,
                    );
                },
            );
        }
        if let Some(menu) = self.ui.get_mut::<MenuBar>(menu_bar) {
            if let Some(th_menu) = menu.menu_mut(2) {
                for item in &mut th_menu.items {
                    item.checked = match item.id {
                        Some(CMD_THEME_DARK) => kind == WorkspaceTheme::Dark,
                        Some(CMD_THEME_LIGHT) => kind == WorkspaceTheme::Light,
                        _ => false,
                    };
                }
            }
        }
        if let Some(bar) = self.ui.get_mut::<StatusBar>(status_bar) {
            bar.set_text(self.status.theme_slot, format!("Theme: {}", kind.label()));
        }
    }

    fn sync_view_menu(&mut self) {
        let menu_bar = self.c().menu_bar;
        if let Some(menu) = self.ui.get_mut::<MenuBar>(menu_bar) {
            if let Some(view_menu) = menu.menu_mut(1) {
                for item in &mut view_menu.items {
                    item.checked = match item.id {
                        Some(CMD_TOGGLE_TREE) => self.tree_visible,
                        Some(CMD_TOGGLE_INSPECTOR) => self.inspector_visible,
                        _ => false,
                    };
                }
            }
        }
    }

    fn handle_command(&mut self, cmd: u64, commands: &mut SceneCommands) {
        let dock_id = self.c().dock_host;
        match cmd {
            CMD_SAVE_LAYOUT => {
                let json = self
                    .ui
                    .get::<DockHost>(dock_id)
                    .map(|dock| dock.save_layout_json());
                match json {
                    Some(Ok(json)) => {
                        self.saved_layout = Some(json);
                        self.set_layout_status("Layout: Saved snapshot");
                    }
                    Some(Err(error)) => {
                        self.set_layout_status(&format!("Cannot save layout: {error}"))
                    }
                    None => self.set_layout_status("Dock host unavailable"),
                }
            }
            CMD_RESTORE_LAYOUT => {
                if let Some(json) = self.saved_layout.clone() {
                    let loaded = self
                        .ui
                        .get::<DockHost>(dock_id)
                        .is_some_and(|dock| dock.load_layout_json(&json));
                    if loaded {
                        self.set_layout_status("Layout: Restored snapshot");
                    } else {
                        self.set_layout_status("Layout restore rejected");
                    }
                } else {
                    self.set_layout_status("Layout: Save a snapshot first (Ctrl+S)");
                }
            }
            CMD_RESET_LAYOUT => {
                self.tree_visible = true;
                self.inspector_visible = true;
                if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
                    let _ = self.popouts.redock_all(dock, self.secondary_queue.as_ref());
                    dock.set_visible("tree", true);
                    dock.set_visible("editor", true);
                    dock.set_visible("inspector", true);
                    arrange_workspace(dock);
                }
                self.sync_view_menu();
                self.set_layout_status("Layout: Reset to default");
            }
            CMD_TOGGLE_TREE => {
                self.tree_visible = !self.tree_visible;
                let vis = self.tree_visible;
                if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
                    dock.set_visible("tree", vis);
                }
                self.sync_view_menu();
            }
            CMD_TOGGLE_INSPECTOR => {
                self.inspector_visible = !self.inspector_visible;
                let vis = self.inspector_visible;
                if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
                    dock.set_visible("inspector", vis);
                }
                self.sync_view_menu();
            }
            CMD_POPOUT_ACTIVE => {
                let target = self
                    .ui
                    .get::<DockHost>(dock_id)
                    .and_then(|dock| {
                        dock.focused_pane_id()
                            .or_else(|| dock.workspace().active_pane_id().map(ToOwned::to_owned))
                    })
                    .unwrap_or_else(|| "editor".to_owned());
                if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
                    let _ = dock.popout_pane(&target, None);
                }
                if !supports_os_popouts() || self.secondary_queue.is_none() {
                    self.pump_popouts(commands);
                }
            }
            CMD_REDOCK_POPOUTS => {
                if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
                    let _ = self.popouts.redock_all(dock, self.secondary_queue.as_ref());
                }
                self.set_layout_status("Layout: Redocked popped-out panes");
            }
            CMD_THEME_DARK => self.apply_theme(WorkspaceTheme::Dark),
            CMD_THEME_LIGHT => self.apply_theme(WorkspaceTheme::Light),
            CMD_QUIT => {
                self.redock_before_exit();
                commands.exit();
            }
            _ => {}
        }
    }

    fn redock_before_exit(&mut self) {
        let dock_id = self.c().dock_host;
        if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            let _ = self.popouts.redock_all(dock, self.secondary_queue.as_ref());
        }
    }

    fn pump_popouts(&mut self, commands: &mut SceneCommands) {
        let dock_id = self.c().dock_host;
        let notices = if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            self.popouts.pump(dock, self.secondary_queue.as_ref())
        } else {
            Vec::new()
        };
        for notice in notices {
            match notice {
                PopoutNotice::Opened { pane_id, .. } => {
                    self.set_layout_status(&format!(
                        "Popped out '{pane_id}' (close window to redock)"
                    ));
                }
                PopoutNotice::ChildAction { source, action, .. } => {
                    self.handle_action(source, action, commands);
                }
                PopoutNotice::ClipboardCopied { pane_id, text, .. } => {
                    self.set_layout_status(&format!(
                        "Copied {} chars from '{pane_id}' popout",
                        text.len()
                    ));
                }
                PopoutNotice::FocusChanged {
                    pane_id,
                    focused: true,
                    ..
                } => {
                    self.set_layout_status(&format!("Popout active: '{pane_id}'"));
                }
                PopoutNotice::Closed {
                    pane_id, redocked, ..
                } => {
                    if redocked {
                        if pane_id == "tree" {
                            self.tree_visible = true;
                        } else if pane_id == "inspector" {
                            self.inspector_visible = true;
                        }
                        self.sync_view_menu();
                    }
                    if redocked {
                        self.set_layout_status(&format!("Redocked '{pane_id}' into workspace"));
                    } else {
                        self.set_layout_status(&format!("Could not redock '{pane_id}'"));
                    }
                }
                PopoutNotice::UnsupportedBrowserPopout { pane_id, .. } => {
                    self.set_layout_status(&format!(
                        "Browser OS popouts unsupported for '{pane_id}'; using in-window float"
                    ));
                }
                PopoutNotice::OpenFailed { pane_id, error, .. } => {
                    self.set_layout_status(&format!("Popout failed for '{pane_id}': {error}"));
                }
                PopoutNotice::FocusChanged { focused: false, .. }
                | PopoutNotice::BoundsChanged { .. } => {}
            }
        }
    }

    fn handle_action(&mut self, source: WidgetId, action: Action, commands: &mut SceneCommands) {
        let title_bar = self.c().title_bar;
        let _tree_widget = self.c().tree_widget;

        match action {
            Action::Command(cmd) => self.handle_command(cmd, commands),
            Action::Custom(ref tag) if source == title_bar => match tag.as_str() {
                window_action::DRAG => commands.drag_window(),
                window_action::MINIMIZE => commands.set_minimized(true),
                window_action::MAXIMIZE => commands.set_maximized(true),
                window_action::RESTORE => commands.set_maximized(false),
                window_action::CLOSE => {
                    self.redock_before_exit();
                    commands.exit();
                }
                _ => {}
            },
            Action::Custom(ref tag) if tag.starts_with("tree.select:") => {
                if let Ok(raw_id) = tag["tree.select:".len()..].parse::<u64>() {
                    let matching = self
                        .node_files
                        .keys()
                        .copied()
                        .find(|id| id.get() == raw_id);
                    if let Some(node_id) = matching {
                        self.open_node_in_editor(node_id);
                    }
                }
            }
            Action::Custom(ref tag) if tag == "dock.close:tree" => {
                self.tree_visible = false;
                self.sync_view_menu();
            }
            Action::Custom(ref tag) if tag == "dock.close:inspector" => {
                self.inspector_visible = false;
                self.sync_view_menu();
            }
            Action::Changed => {
                self.set_layout_status("Layout: Modified (Ctrl+S to save)");
            }
            _ => {}
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl DockDemoScene {
    // Report the arranged geometry used for real hit testing. Do not infer
    // splitter positions from the original ratios after a resize.
    fn publish_geometry(&self) {
        let Some(canvas) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.get_element_by_id("horizon-canvas"))
            .filter(|c| c.has_attribute("data-workflow"))
        else {
            return;
        };
        let Some(dock) = self.ui.get::<DockHost>(self.c().dock_host) else {
            return;
        };
        let Some(tree) = dock.pane_content_bounds("tree") else {
            return;
        };
        let publish = |key: &str, value: &str| {
            if canvas.get_attribute(key).as_deref() != Some(value) {
                let _ = canvas.set_attribute(key, value);
            }
        };
        publish("data-file", self.current_file);
        if dock.has_pane_ui("editor")
            && let Some(editor) = dock
                .ensure_pane_ui("editor")
                .get::<CodeEditor>(self.c().editor_widget)
        {
            publish(
                "data-document-bytes",
                &editor.document().text().len().to_string(),
            );
        }
        let ws = dock.workspace();
        let mut tabs = Vec::new();
        for (index, group) in ws.arranged_groups().iter().enumerate() {
            for tab in &group.tabs {
                let at = tab.rect.center();
                let active = group.active_pane_id.as_ref() == Some(&tab.pane_id);
                tabs.push(format!(
                    "{},{index},{},{},{active}",
                    tab.pane_id, at.x, at.y
                ));
            }
        }
        publish("data-tabs", &tabs.join(";"));
        let Some(split) = ws
            .arranged_splitters()
            .iter()
            .find(|s| s.hit_rect.height > s.hit_rect.width)
        else {
            return;
        };
        let point = split.hit_rect.center();
        let geometry = format!(
            "{},{},{},{},{}",
            point.x,
            point.y,
            split.ratio,
            tree.width,
            self.saved_layout.is_some()
        );
        publish("data-dock", &geometry);
    }
}

impl Scene for DockDemoScene {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        self.build_ui();
        self.fit_layout(c.viewport);
        self.secondary_queue = c.resources.get::<SecondaryWindowQueue>().cloned();
        let dock_id = self.c().dock_host;
        if let Some(dock) = self.ui.get::<DockHost>(dock_id) {
            let os_enabled = self.popouts.attach(dock, self.secondary_queue.as_ref());
            if !os_enabled && !supports_os_popouts() {
                self.set_layout_status("Portable mode: intra-window floating enabled");
            }
        }
    }

    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        if self.quit_after > 0.0 {
            self.elapsed += dt;
            if self.elapsed >= self.quit_after {
                self.redock_before_exit();
                c.exit();
                return;
            }
        }

        self.fit_layout(c.viewport);
        c.update_ui(&mut self.ui, dt);

        let actions: Vec<_> = self.ui.drain_actions().collect();
        for (source, action) in actions {
            self.handle_action(source, action, c.commands);
        }

        self.pump_popouts(c.commands);

        if c.input.modifiers.primary() && c.input.modifiers.shift && c.input.pressed(Key::P) {
            self.handle_command(CMD_POPOUT_ACTIVE, c.commands);
        } else if c.input.modifiers.primary() && c.input.pressed(Key::S) {
            self.handle_command(CMD_SAVE_LAYOUT, c.commands);
        } else if c.input.modifiers.primary() && c.input.pressed(Key::L) {
            self.handle_command(CMD_RESTORE_LAYOUT, c.commands);
        } else if c.input.modifiers.primary() && c.input.pressed(Key::R) {
            self.handle_command(CMD_RESET_LAYOUT, c.commands);
        } else if c.input.modifiers.alt && c.input.pressed(Key::F4) {
            self.handle_command(CMD_QUIT, c.commands);
        }
    }

    fn draw(&mut self, _c: &mut SceneContext<'_>, f: &mut Frame) {
        f.clear_color = self.theme_kind.theme().background;
        f.draw_ui(&mut self.ui);
        #[cfg(target_arch = "wasm32")]
        self.publish_geometry();
    }

    fn close_requested(&mut self, _c: &mut SceneContext<'_>) -> bool {
        self.redock_before_exit();
        true
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn parse_args() -> (WorkspaceTheme, f32) {
    let mut theme = WorkspaceTheme::Dark;
    let mut quit_after = 0.0f32;
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--theme" if i + 1 < args.len() => {
                theme = WorkspaceTheme::parse(&args[i + 1]);
                i += 2;
            }
            arg if arg.starts_with("--theme=") => {
                theme = WorkspaceTheme::parse(&arg["--theme=".len()..]);
                i += 1;
            }
            "--quit-after" if i + 1 < args.len() => {
                if let Ok(sec) = args[i + 1].parse::<f32>() {
                    quit_after = sec.max(0.0);
                }
                i += 2;
            }
            arg if arg.starts_with("--quit-after=") => {
                if let Ok(sec) = arg["--quit-after=".len()..].parse::<f32>() {
                    quit_after = sec.max(0.0);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    (theme, quit_after)
}

fn main() -> Result<(), horizon::RunError> {
    #[cfg(not(target_arch = "wasm32"))]
    let (theme, quit_after) = parse_args();
    #[cfg(target_arch = "wasm32")]
    let (theme, quit_after) = (WorkspaceTheme::Dark, 0.0);
    let mut config = EngineConfig::new("Horizon Dock Workspace", 1280, 760);
    #[cfg(target_arch = "wasm32")]
    {
        config.window.canvas_id = Some("horizon-canvas".into());
    }
    if quit_after <= 0.0 {
        config = config.application();
    }
    config.window.decorations = false;
    config.window.resizable = true;
    config.window.vsync = true;
    config.clear_color = theme.theme().background;
    GameEngine::new(config).run(DockDemoScene::new(theme, quit_after))
}

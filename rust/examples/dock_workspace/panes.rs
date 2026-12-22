use std::collections::HashMap;

use horizon::syntax::Language;
use horizon::ui::controls::Label;
use horizon::ui::editor::CodeEditor;
use horizon::ui::tree::{TreeNodeId, TreeView};
use horizon::ui::tree_widget::TreeWidget;
use horizon::ui::{Theme, WidgetId};

/// Populates the interactive project explorer tree and returns a file lookup map
/// from `TreeNodeId` to `(display_path, sample_source)`.
pub fn build_explorer_tree() -> (
    TreeWidget,
    HashMap<TreeNodeId, (&'static str, &'static str)>,
) {
    let mut tree = TreeView::new();
    let mut files = HashMap::new();

    let project = tree.create_node("Horizon Workspace");
    let src = tree.create_node("src");
    let main_rs = tree.create_node("main.rs");
    let lib_rs = tree.create_node("lib.rs");
    let ui = tree.create_node("ui");
    let dock_rs = tree.create_node("dock_widget.rs");
    let tree_rs = tree.create_node("tree_widget.rs");
    let readme = tree.create_node("README.md");

    tree.add_root(project);
    tree.add_child(project, src);
    tree.add_child(src, main_rs);
    tree.add_child(src, lib_rs);
    tree.add_child(project, ui);
    tree.add_child(ui, dock_rs);
    tree.add_child(ui, tree_rs);
    tree.add_child(project, readme);

    if let Some(n) = tree.node_mut(main_rs) {
        n.badge = "M".into();
        n.detail = "1.2 KB".into();
    }
    if let Some(n) = tree.node_mut(dock_rs) {
        n.badge = "U".into();
        n.detail = "32 KB".into();
    }

    tree.expand(project);
    tree.expand(src);
    tree.expand(ui);
    tree.select(Some(main_rs));

    files.insert(
        main_rs,
        (
            "src/main.rs",
            r#"//! Horizon 2D Dock Workspace demo
use horizon::{EngineConfig, GameEngine};

fn main() -> Result<(), horizon::RunError> {
    let config = EngineConfig::new("Horizon Dock Workspace", 1280, 760).application();
    println!("Launching dock workspace...");
    let _ = config;
    Ok(())
}
"#,
        ),
    );
    files.insert(
        lib_rs,
        (
            "src/lib.rs",
            r#"pub mod layout;
pub mod theme;

pub fn workspace_version() -> &'static str {
    "2D Horizon Docking (Rust + wgpu)"
}
"#,
        ),
    );
    files.insert(
        dock_rs,
        (
            "ui/dock_widget.rs",
            r#"// DockHost hosts split/tabbed/floating panes with live embedded Ui instances.
// Drag pane headers or tabs to split, tab, float, or redock; drag splitters to resize.
pub fn describe_docking() -> &'static str {
    "Interactive DockHost with layout JSON persistence"
}
"#,
        ),
    );
    files.insert(
        tree_rs,
        (
            "ui/tree_widget.rs",
            r#"// TreeWidget provides virtualized row painting, keyboard navigation,
// drag/copy reordering, inline rename (F2), and inline row actions.
pub fn supports_virtualized_rows() -> bool {
    true
}
"#,
        ),
    );
    files.insert(
        readme,
        (
            "README.md",
            r#"# Horizon Dock Workspace

- Drag tabs/headers to redock Left, Right, Top, Bottom, Tab, or Float.
- Drag splitters between docked panes to resize.
- Click tree items to open files in the CodeEditor pane.
- Save Layout (Ctrl+S), Restore Layout (Ctrl+L), Reset Layout (Ctrl+R).
"#,
        ),
    );

    (TreeWidget::new(tree), files)
}

pub fn build_code_editor(initial_text: &str) -> CodeEditor {
    let mut editor = CodeEditor::new(initial_text);
    editor.set_language(Language::Rust);
    editor
}

pub fn sync_inspector_labels(
    ui: &mut horizon::ui::Ui,
    summary_id: WidgetId,
    layout_id: WidgetId,
    active_file: &str,
    summary: &str,
    theme: Theme,
) {
    if let Some(lbl) = ui.get_mut::<Label>(summary_id) {
        lbl.set_text(format!("Active file: {active_file}"));
        lbl.color = Some(theme.text);
    }
    if let Some(lbl) = ui.get_mut::<Label>(layout_id) {
        lbl.set_text(summary);
        lbl.color = Some(theme.muted);
    }
}

//! The editors of the example as the tooling service sees them: widgets of the [`Ui`], reached by
//! the document each stands for.

use std::collections::HashMap;

use horizon::ui::editor::CodeEditor;
use horizon::ui::tooling::{DocumentId, EditorSet};
use horizon::ui::{Ui, WidgetId};

/// The widget of each followed document. Built each time it is needed over the borrowed [`Ui`].
pub struct UiEditors<'a> {
    pub ui: &'a mut Ui,
    pub widgets: &'a HashMap<DocumentId, WidgetId>,
}

impl EditorSet for UiEditors<'_> {
    fn editor_mut(&mut self, id: DocumentId) -> Option<&mut CodeEditor> {
        let widget = *self.widgets.get(&id)?;
        self.ui.get_mut::<CodeEditor>(widget)
    }
}

/// The document a widget stands for.
pub fn document_of(
    widgets: &HashMap<DocumentId, WidgetId>,
    widget: WidgetId,
) -> Option<DocumentId> {
    widgets
        .iter()
        .find(|(_, candidate)| **candidate == widget)
        .map(|(id, _)| *id)
}

/// Use native separators for source keys. Windows opens a mixed-separator
/// path, but a debugger can fail to bind it to the PDB's source file.
pub fn source_key(path: &std::path::Path) -> String {
    let key = path.to_string_lossy();
    if cfg!(windows) {
        key.replace('/', "\\")
    } else {
        key.into_owned()
    }
}

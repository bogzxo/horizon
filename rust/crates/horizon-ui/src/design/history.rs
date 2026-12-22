use crate::runtime::{Ui, WidgetId};
use horizon_core::Rect;
use horizon_layout::Style;

/// Snapshot of a widget's layout style and resolved bounds at a point in time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleSnapshot {
    pub style: Style,
    pub bounds: Rect,
}

/// Single widget style transition inside a [`TransformEdit`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidgetTransformEntry {
    pub id: WidgetId,
    pub before: Style,
    pub after: Style,
}

/// Atomic undoable transformation across one or more selected widgets.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformEdit {
    pub label: String,
    pub entries: Vec<WidgetTransformEntry>,
}

impl TransformEdit {
    pub fn new(label: impl Into<String>, entries: Vec<WidgetTransformEntry>) -> Self {
        Self {
            label: label.into(),
            entries,
        }
    }

    pub fn is_noop(&self) -> bool {
        self.entries.iter().all(|e| e.before == e.after)
    }
}

/// Bounded undo/redo stack for designer style transformations on [`Ui`].
#[derive(Clone, Debug)]
pub struct TransformHistory {
    undo_stack: Vec<TransformEdit>,
    redo_stack: Vec<TransformEdit>,
    max_entries: usize,
}

impl Default for TransformHistory {
    fn default() -> Self {
        Self::new(128)
    }
}

impl TransformHistory {
    pub fn new(max_entries: usize) -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo_stack.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo_stack.last().map(|e| e.label.as_str())
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    /// Pushes a non-empty, non-noop edit and clears redo history.
    pub fn push(&mut self, edit: TransformEdit) -> bool {
        if edit.entries.is_empty() || edit.is_noop() {
            return false;
        }
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(edit);
        self.redo_stack.clear();
        true
    }

    /// Reverts the latest edit onto `ui`, returning the reverted edit's label.
    pub fn undo(&mut self, ui: &mut Ui) -> Option<String> {
        let edit = self.undo_stack.pop()?;
        for entry in edit.entries.iter().rev() {
            ui.set_style(entry.id, entry.before);
        }
        let label = edit.label.clone();
        self.redo_stack.push(edit);
        Some(label)
    }

    /// Re-applies the latest undone edit onto `ui`, returning its label.
    pub fn redo(&mut self, ui: &mut Ui) -> Option<String> {
        let edit = self.redo_stack.pop()?;
        for entry in &edit.entries {
            ui.set_style(entry.id, entry.after);
        }
        let label = edit.label.clone();
        self.undo_stack.push(edit);
        Some(label)
    }
}

//! A transient, searchable list. IDs refer to original entries even after filtering.
use horizon::layout::Style;
use horizon::prelude::Vec2;
use horizon::text::TextPosition;
use horizon::tooling::{Place, PositionEncodingKind};
use horizon::ui::{
    Action, Ui, WidgetId,
    commands::Choice,
    editor::CodeEditor,
    menus::CommandPalette,
    tooling::{DocumentId, ToolingCodeAction, ToolingService, checked_position},
};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Location(DocumentId, TextPosition, u64),
    Action(usize),
    Stale,
    Cancel,
}
pub struct Picker {
    pub widget: WidgetId,
    previous: Option<WidgetId>,
    rows: Vec<Option<Pick>>,
}
impl Picker {
    fn open(ui: &mut Ui, title: &str, entries: Vec<(String, Option<Pick>)>) -> Self {
        let (items, rows): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .enumerate()
            .map(|(i, (title, pick))| (Choice::new(format!("result-{i}"), title), pick))
            .unzip();
        let mut palette = CommandPalette::new(items);
        palette.set_placeholder(title);
        for (i, row) in rows.iter().enumerate() {
            if row.is_none() {
                palette.set_choice_enabled(&format!("result-{i}"), false);
            }
        }
        let screen = ui.viewport();
        let size = Vec2::new(
            640f32.min(screen.width.max(1.)),
            (68. + 28. * rows.len().clamp(1, 10) as f32).min(screen.height.max(1.)),
        );
        let previous = ui.focused();
        let widget = ui.add(palette);
        ui.set_style(
            widget,
            Style {
                size,
                ..Default::default()
            },
        );
        ui.set_modal(widget, true);
        ui.set_keyboard_focus(Some(widget));
        Self {
            widget,
            rows,
            previous,
        }
    }

    pub fn locations(
        ui: &mut Ui,
        tools: &ToolingService,
        widgets: &HashMap<DocumentId, WidgetId>,
        places: &[Place],
        encoding: PositionEncodingKind,
    ) -> Self {
        let entries = places
            .iter()
            .map(|p| {
                let dest = tools.document_at(&p.path).and_then(|id| {
                    let doc = ui.get::<CodeEditor>(*widgets.get(&id)?)?.document();
                    let at = checked_position(doc, p.range.start, encoding).ok()?;
                    let end = checked_position(doc, p.range.end, encoding).ok()?;
                    (at <= end).then_some(Pick::Location(id, at, doc.version()))
                });
                let label = format!(
                    "{}:{}:{}{}",
                    p.path,
                    p.range.start.line.saturating_add(1),
                    p.range.start.character.saturating_add(1),
                    if dest.is_some() { "" } else { " (unavailable)" }
                );
                (label, dest)
            })
            .collect();
        Self::open(ui, "Locations", entries)
    }

    pub fn actions(
        ui: &mut Ui,
        widgets: &HashMap<DocumentId, WidgetId>,
        actions: &[(Option<String>, ToolingCodeAction)],
    ) -> Self {
        let entries = actions
            .iter()
            .enumerate()
            .map(|(i, (_, a))| {
                let enabled = !a.edit.invalid
                    && a.edit.operations.is_empty()
                    && (!a.edit.is_empty() || a.command.is_some())
                    && a.files.iter().all(|file| {
                        file.document
                            .and_then(|id| widgets.get(&id))
                            .and_then(|&w| ui.get::<CodeEditor>(w))
                            .is_some_and(|e| !e.read_only)
                    });
                (
                    format!("{}{}", a.title, if enabled { "" } else { " (unavailable)" }),
                    enabled.then_some(Pick::Action(i)),
                )
            })
            .collect();
        Self::open(ui, "Code actions", entries)
    }

    pub fn outcome(
        &self,
        ui: &Ui,
        widgets: &HashMap<DocumentId, WidgetId>,
        source: WidgetId,
        action: &Action,
    ) -> Option<Pick> {
        if source != self.widget {
            return None;
        }
        match action {
            Action::Custom(tag) if tag == "close" || tag == "dismiss" => Some(Pick::Cancel),
            Action::Submitted(key) => {
                let i = key.strip_prefix("result-")?.parse::<usize>().ok()?;
                let pick = (*self.rows.get(i)?)?;
                if let Pick::Location(id, _, version) = pick
                    && widgets
                        .get(&id)
                        .and_then(|&w| ui.get::<CodeEditor>(w))
                        .is_none_or(|e| e.document().version() != version)
                {
                    return Some(Pick::Stale);
                }
                Some(pick)
            }
            _ => None,
        }
    }
    pub fn enabled(&self, i: usize) -> bool {
        self.rows.get(i).is_some_and(Option::is_some)
    }
    pub fn close(self, ui: &mut Ui) {
        ui.set_modal(self.widget, false);
        ui.remove(self.widget);
        ui.set_focus(self.previous);
    }
}

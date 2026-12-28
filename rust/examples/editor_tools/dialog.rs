//! The dialog that edits how a language server or a debug adapter is started: a card of labelled
//! text boxes over the editors, with Start and Cancel. Nothing is started by opening it, only
//! by pressing Start (or Enter in a box), which is the user's explicit action.

use horizon::layout::{Direction, Fill, Layout, Style};
use horizon::prelude::*;
use horizon::ui::controls::{Button, Label, TextBox};
use horizon::ui::look::Variant;
use horizon::ui::panels::Panel;
use horizon::ui::{Action, Ui, WidgetId};

use super::launch::{AdapterLaunch, ServerLaunch};

const CARD_WIDTH: f32 = 560.0;
const LONGEST_FIELD: usize = 1024;

/// What is being edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Server,
    Adapter,
}

/// What a press in the dialog meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Start,
    Cancel,
}

/// One labelled line of the form.
struct Field {
    key: &'static str,
    input: WidgetId,
}

pub struct LaunchDialog {
    pub target: Target,
    card: WidgetId,
    fields: Vec<Field>,
    start: WidgetId,
    cancel: WidgetId,
    problem: WidgetId,
}

impl LaunchDialog {
    /// Opens the dialog for a server, filled with what is known of it. `restart` says a server is
    /// running, which Start replaces.
    pub fn for_server(ui: &mut Ui, launch: &ServerLaunch, running: bool) -> Self {
        let title = if running {
            "Restart language server"
        } else {
            "Start language server"
        };
        let help = "Program and arguments as one line, quote what has spaces; {root} is the folder. \
                    Nothing runs through a shell.";
        Self::open(
            ui,
            Target::Server,
            title,
            help,
            if running { "Restart" } else { "Start" },
            &[
                ("name", "Name", &launch.name),
                ("command", "Command", &launch.command_line),
                ("language", "Language id", &launch.language_id),
                ("extensions", "Extensions", &launch.extensions),
                ("root", "Root folder", &launch.root),
            ],
        )
    }

    pub fn for_adapter(ui: &mut Ui, launch: &AdapterLaunch, running: bool) -> Self {
        let title = if running {
            "Restart debugger"
        } else {
            "Start debugger"
        };
        let help = "Adapter and arguments as one line. Kind is coreclr, debugpy or lldb-dap. \
                    The program is started by the adapter, never by a shell. \
                    A process id attaches to it instead.";
        Self::open(
            ui,
            Target::Adapter,
            title,
            help,
            if running { "Restart" } else { "Launch" },
            &[
                ("command", "Adapter", &launch.command_line),
                ("kind", "Type", &launch.kind),
                ("program", "Program", &launch.program),
                ("arguments", "Arguments", &launch.program_arguments),
                ("folder", "Working folder", &launch.working_directory),
                (
                    "attach",
                    "Attach to process id (empty: launch)",
                    &launch.attach_process,
                ),
            ],
        )
    }

    fn open(
        ui: &mut Ui,
        target: Target,
        title: &str,
        help: &str,
        start_label: &str,
        values: &[(&'static str, &str, &String)],
    ) -> Self {
        let theme = ui.theme;
        let card = ui.add(
            Panel::new()
                .with_color(theme.elevated)
                .with_outline(theme.border)
                .with_radius(8.0),
        );
        ui.set_z(card, 100);
        ui.set_style(
            card,
            Style {
                size: vec2(CARD_WIDTH, 0.0),
                anchor: Origin::Center,
                pivot: Some(Origin::Center),
                padding: Insets::all(16.0),
                layout: Layout::Stack {
                    direction: Direction::Vertical,
                    spacing: 6.0,
                    stretch: true,
                },
                ..Default::default()
            },
        );
        let mut heading = Label::new(title);
        heading.size = 16.0;
        ui.add_child(card, heading);
        let mut note = Label::new(help);
        note.size = 11.0;
        note.wrap = true;
        note.color = Some(theme.muted);
        ui.add_child(card, note);

        let mut fields = Vec::with_capacity(values.len());
        for (key, label, value) in values {
            let mut caption = Label::new(*label);
            caption.size = 12.0;
            caption.color = Some(theme.muted);
            ui.add_child(card, caption);
            let mut input = TextBox::new((*value).clone());
            input.set_max_length(LONGEST_FIELD);
            let input = ui.add_child(card, input);
            fields.push(Field { key, input });
        }
        let mut problem = Label::new("");
        problem.size = 12.0;
        problem.wrap = true;
        problem.color = Some(theme.danger);
        let problem = ui.add_child(card, problem);

        let row = ui.add_child(card, Panel::new());
        ui.set_style(
            row,
            Style {
                fill: Fill::Horizontal,
                size: vec2(0.0, 32.0),
                layout: Layout::Stack {
                    direction: Direction::Horizontal,
                    spacing: 8.0,
                    stretch: false,
                },
                ..Default::default()
            },
        );
        let start = ui.add_child(row, Button::new(start_label).with_variant(Variant::Primary));
        let cancel = ui.add_child(row, Button::new("Cancel"));

        if let Some(first) = fields.first() {
            ui.set_focus(Some(first.input));
        }
        Self {
            target,
            card,
            fields,
            start,
            cancel,
            problem,
        }
    }

    /// What the dialog's lines say now, by their keys.
    pub fn value(&self, ui: &Ui, key: &str) -> String {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .and_then(|field| ui.get::<TextBox>(field.input))
            .map(|input| input.text().to_owned())
            .unwrap_or_default()
    }

    /// Puts text in a line of the form, as typing in it would.
    #[allow(dead_code)] // read by the workflow tests
    pub fn set_value(&self, ui: &mut Ui, key: &str, text: &str) {
        let input = self
            .fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| field.input);
        if let Some(input) = input.and_then(|input| ui.get_mut::<TextBox>(input)) {
            input.set_text(text);
        }
    }

    /// The widget of a line, for what reports on it (a press, a submit).
    #[allow(dead_code)] // read by the workflow tests
    pub fn field_widget(&self, key: &str) -> Option<WidgetId> {
        self.fields
            .iter()
            .find(|field| field.key == key)
            .map(|field| field.input)
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn start_button(&self) -> WidgetId {
        self.start
    }

    #[allow(dead_code)] // read by the workflow tests
    pub fn cancel_button(&self) -> WidgetId {
        self.cancel
    }

    /// What the dialog shows of a problem now.
    #[allow(dead_code)] // read by the workflow tests
    pub fn problem_text<'a>(&self, ui: &'a Ui) -> &'a str {
        ui.get::<Label>(self.problem)
            .map_or("", |label| label.text())
    }

    /// The server the lines describe, as typed.
    pub fn server(&self, ui: &Ui) -> ServerLaunch {
        ServerLaunch {
            name: self.value(ui, "name"),
            command_line: self.value(ui, "command"),
            language_id: self.value(ui, "language"),
            extensions: self.value(ui, "extensions"),
            root: self.value(ui, "root"),
        }
    }

    /// The adapter the lines describe, as typed.
    pub fn adapter(&self, ui: &Ui) -> AdapterLaunch {
        AdapterLaunch {
            command_line: self.value(ui, "command"),
            kind: self.value(ui, "kind"),
            program: self.value(ui, "program"),
            program_arguments: self.value(ui, "arguments"),
            working_directory: self.value(ui, "folder"),
            attach_process: self.value(ui, "attach"),
        }
    }

    /// Shows why Start did not start anything, in the dialog, where the user is looking.
    pub fn show_problem(&self, ui: &mut Ui, text: &str) {
        if let Some(label) = ui.get_mut::<Label>(self.problem) {
            label.set_text(text);
        }
    }

    /// What an action of the UI means for the dialog, `None` when it is not the dialog's.
    pub fn outcome(&self, source: WidgetId, action: &Action) -> Option<Outcome> {
        match action {
            Action::Pressed if source == self.start => Some(Outcome::Start),
            Action::Pressed if source == self.cancel => Some(Outcome::Cancel),
            Action::Submitted(_) if self.fields.iter().any(|field| field.input == source) => {
                Some(Outcome::Start)
            }
            _ => None,
        }
    }

    /// Takes the dialog away, with everything in it.
    pub fn close(self, ui: &mut Ui) {
        ui.set_focus(None);
        ui.remove(self.card);
    }
}

//! What a program asks who sits before its window: whether it may go on, which file, and where one goes.
use hidl_std::ui::{Asked, Question};
use horizon::core::Origin;
use horizon::glam;
use horizon::layout::{Fill, Style};
use horizon::ui::dialogs::{Dialog, DialogOutcome, FileFilter};
use horizon::ui::file_browser::{FileDialogRequest, UIFileDialogOutcome};
use horizon::ui::platform::{
    ConfirmAlertRequest, DialogWakeCallback, PendingDialogSlot, PlatformDialogOutcome, PlatformDialogs, PortableDialogModal,
};
use horizon::ui::{Ui, WidgetId};
use std::collections::VecDeque;
use std::io::IsTerminal;

/// Over everything that a layout has.
pub const ABOVE: i32 = 1_000_000;

enum Up {
    /// In the window.
    Here(WidgetId),
    /// The system has a window of its own for it.
    There(PendingDialogSlot),
}

/// Says in a window of the system why a published program ended. It has no terminal, so nobody would know otherwise.
pub fn tell_failure(why: &str) {
    if is_quiet() || std::io::stderr().is_terminal() {
        return;
    }
    let name = std::env::current_exe().ok().and_then(|own| Some(own.file_stem()?.to_string_lossy().into_owned()));
    let dialog = rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error);
    dialog.set_title(name.unwrap_or_else(|| "Error".into())).set_description(why).show();
}

/// The questions of a program. One after the other, as the next one may not be needed any more.
#[derive(Default)]
pub struct Asks {
    waiting: VecDeque<Question>,
    now: Option<(Question, Up)>,
    /// Who had the keyboard before.
    focus: Option<WidgetId>,
}

impl Asks {
    pub fn add(&mut self, question: Question) {
        self.waiting.push_back(question);
    }

    /// Whether a widget belongs to a question and not to the layout.
    pub fn has(&self, widget: WidgetId) -> bool {
        matches!(&self.now, Some((_, Up::Here(own))) if *own == widget)
    }

    /// Hears the answer to the question that is up and shows the next one. Gives whether one of both has happened.
    pub fn follow(&mut self, ui: &mut Ui, wake: Option<DialogWakeCallback>) -> bool {
        let is_answered = self.hear(ui);
        if self.now.is_some() {
            return is_answered;
        }
        let Some(question) = self.waiting.pop_front() else { return is_answered };
        let of_system = match (&question.kind, wake) {
            (Asked::Confirm { .. }, _) => None,
            (kind, Some(wake)) if !is_quiet() => PlatformDialogs::spawn_request(&files(kind), Some(wake)),
            _ => None,
        };
        let up = of_system.map_or_else(|| Up::Here(show(ui, &question.kind)), Up::There);
        self.now = Some((question, up));
        true
    }

    fn hear(&mut self, ui: &mut Ui) -> bool {
        let Some((question, up)) = &self.now else { return false };
        let answer = match up {
            Up::There(slot) => slot.take(),
            Up::Here(id) => match &question.kind {
                Asked::Confirm { .. } => ui.get::<Dialog>(*id).and_then(Dialog::outcome).map(|outcome| {
                    PlatformDialogOutcome::Alert(matches!(outcome, DialogOutcome::Choice { index: 0, .. }))
                }),
                _ => ui.get_mut::<PortableDialogModal>(*id).and_then(PortableDialogModal::take_file_outcome).map(PlatformDialogOutcome::File),
            },
        };
        let Some(answer) = answer else { return false };
        if let Up::Here(id) = *up {
            ui.set_modal(id, false);
            ui.remove(id);
            ui.set_focus(self.focus.take().filter(|&id| ui.is_alive(id)));
        }
        match answer {
            PlatformDialogOutcome::Alert(yes) => question.agreed(yes),
            PlatformDialogOutcome::File(UIFileDialogOutcome::Picked(path)) => question.file(Some(path)),
            PlatformDialogOutcome::File(UIFileDialogOutcome::PickedMany(paths)) => question.file(paths.into_iter().next()),
            _ => question.file(None),
        }
        self.now = None;
        true
    }

    /// Who has the keyboard gets it back after the question.
    pub fn note_focus(&mut self, ui: &Ui) {
        if self.now.is_none() {
            self.focus = ui.focused();
        }
    }

    /// The window is gone, so nobody can answer any more.
    pub fn end(&mut self) {
        let now = self.now.take().map(|(question, _)| question);
        for question in now.into_iter().chain(self.waiting.drain(..)) {
            decline(&question);
        }
    }
}

/// The answer of somebody who closes a question.
fn decline(question: &Question) {
    match question.kind {
        Asked::Confirm { .. } => question.agreed(false),
        _ => question.file(None),
    }
}

/// Asks before there is a window, with one of the system.
pub fn without_window(question: &Question) {
    if is_quiet() {
        question.fail("No window is open for this dialog");
        return;
    }
    if let Asked::Confirm { question: title, detail, yes, no, danger } = &question.kind {
        let request = ConfirmAlertRequest::new(title, detail).with_labels(yes, no).critical(*danger);
        question.agreed(PlatformDialogs::confirm_alert(&request));
        return;
    }
    let request = files(&question.kind);
    question.file(match question.kind {
        Asked::Save { .. } => PlatformDialogs::save_file(&request),
        _ => PlatformDialogs::open_file(&request),
    });
}

/// Whether the windows are for a test on a computer that somebody works at. The system's own would come up over their work, and no
/// test could press what is in them.
pub fn is_quiet() -> bool {
    std::env::var("HORIZON_WINDOW").is_ok_and(|level| level == "background") || std::env::var_os("HORIZON_SCREENSHOT").is_some()
}

fn files(kind: &Asked) -> FileDialogRequest {
    let folder = std::env::current_dir().map(|folder| folder.to_string_lossy().into_owned()).unwrap_or_default();
    let (request, endings) = match kind {
        Asked::Save { title, name, endings } => (FileDialogRequest::save(title, folder, name), endings),
        Asked::Open { title, endings } => (FileDialogRequest::open(title, folder), endings),
        Asked::Confirm { question, .. } => return FileDialogRequest::open(question, folder),
    };
    let endings: Vec<_> = endings.iter().map(|ending| ending.trim_start_matches(['*', '.'])).filter(|ending| !ending.is_empty()).collect();
    if endings.is_empty() {
        return request;
    }
    let patterns: Vec<_> = endings.iter().map(|ending| format!("*.{ending}")).collect();
    let name = format!("{} ({})", endings.join(", "), patterns.join(", "));
    request.with_filters(vec![FileFilter::new(name, &patterns.join(";")), FileFilter::all()])
}

/// Shows what asks over everything else in the window.
fn show(ui: &mut Ui, kind: &Asked) -> WidgetId {
    let (id, style) = match kind {
        Asked::Confirm { question, detail, yes, no, danger } => {
            let dialog = match danger {
                true => Dialog::danger_confirm(question, detail, yes, no),
                false => Dialog::confirm(question, detail, yes, no),
            };
            (ui.add(dialog), Style { fill: Fill::Both, ..Style::default() })
        }
        _ => {
            let request = files(kind);
            let roots = vec![request.directory.clone()];
            let id = ui.add(PortableDialogModal::from_file_request_native(request, roots));
            (id, Style { anchor: Origin::Center, pivot: Some(Origin::Center), size: glam::vec2(720.0, 480.0), ..Style::default() })
        }
    };
    ui.set_style(id, style);
    ui.set_z(id, ABOVE);
    ui.set_modal(id, true);
    ui.set_focus(Some(id));
    id
}

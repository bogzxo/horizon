//! Questions as they are asked: something isn't saved, something can't be undone, a command that runs, more text than there is
//! room for, buttons that don't fit beside each other, and one that names who asks. The first one is answered with the keyboard,
//! the second with Escape.
use horizon::prelude::*;
use horizon_ui::compositor::{ModuleId, UiCompositor};
use horizon_ui::dialogs::{Dialog, DialogChoice, DialogOutcome};
use horizon_ui::look::Icon;
use horizon_ui::prelude::*;

use crate::GalleryScene;
use crate::harness::Script;
use crate::ui_check::{CheckState, UiCheckScene};

struct Dialogs {
    compositor: UiCompositor,
    module: ModuleId,
    asked: Vec<WidgetId>,
}

impl Dialogs {
    fn ui(&self) -> &Ui {
        &self.compositor.module(self.module).unwrap().ui
    }

    fn ui_mut(&mut self) -> &mut Ui {
        &mut self.compositor.module_mut(self.module).unwrap().ui
    }

    fn focus(&mut self, at: usize) {
        let id = self.asked[at];
        self.ui_mut().set_focus(Some(id));
    }

    fn dialog(&self, at: usize) -> &Dialog {
        self.ui().get::<Dialog>(self.asked[at]).expect("a dialog")
    }

    fn answer(&self, at: usize) -> Option<&str> {
        match self.dialog(at).outcome()? {
            DialogOutcome::Choice { label, .. } => Some(label),
            DialogOutcome::Cancelled => None,
        }
    }
}

impl CheckState for Dialogs {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }

    fn status(&self) -> String {
        (0..self.asked.len()).filter_map(|at| self.answer(at)).collect::<Vec<_>>().join("    ")
    }
}

fn questions() -> Vec<(Dialog, Rect)> {
    let save = Dialog::new(
        "Save 2 files before Hex closes?",
        "PlayerController.hor, 6 lines changed\nGate.hor, 4 lines changed",
        vec![DialogChoice::new("Save Both"), DialogChoice::new("Don't Save"), DialogChoice::new("Cancel")],
    );
    let delete = Dialog::new(
        "Delete the branch slower-gate?",
        "2 commits are only there, \u{201c}The gate sinks deeper\u{201d} and \u{201c}The weather turns more slowly\u{201d}. They are lost with it.",
        vec![DialogChoice::new("Delete It").risky(true), DialogChoice::new("Show the Commits").aside(), DialogChoice::new("Keep It")],
    );
    let run = Dialog::danger_confirm(
        "Run a task of this folder?",
        "Nobody has said yet that this folder can be trusted. The shell would run",
        "Run It",
        "Don't Run",
    )
    .with_code("cargo run --release --package river_run --example the_long_way_round -- --scene D:\\Games\\river_run\\scenes\\Main.scene.hor");
    let lines = (1..=30).map(|at| format!(".git/hooks/number-{at}")).collect::<Vec<_>>().join("\n");
    let long = Dialog::danger_confirm("Run the hooks of river_run?", lines, "Run Them", "Don't Run");
    let narrow = Dialog::new(
        "Trust river_run?",
        "Git runs these files when something is committed.",
        vec![DialogChoice::new("Trust and Continue").risky(true), DialogChoice::new("Commit without the Project's Hooks"), DialogChoice::new("Cancel")],
    )
    .with_card_width(280.0);
    let known = Dialog::info("Hex is up to date", "5.0 is the newest there is.");
    let asked_for = Dialog::new("Which format?", "The file has 1,204 lines.", vec![DialogChoice::new("CSV"), DialogChoice::new("Cancel")])
        .asked_by(Icon::EXTENSIONS, "Tidy Tables", "an extension");
    vec![
        (save, Rect::new(20.0, 90.0, 500.0, 240.0)),
        (delete, Rect::new(550.0, 90.0, 500.0, 240.0)),
        (run, Rect::new(1080.0, 90.0, 500.0, 300.0)),
        (long, Rect::new(20.0, 400.0, 500.0, 320.0)),
        (narrow, Rect::new(620.0, 400.0, 320.0, 340.0)),
        (known, Rect::new(1080.0, 400.0, 500.0, 200.0)),
        (asked_for, Rect::new(1080.0, 610.0, 500.0, 220.0)),
    ]
}

pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(1600., 900.));
    let module = compositor.create_named("dialogs");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let asked = questions().into_iter().map(|(dialog, at)| {
        let id = ui.add(dialog.with_dims(false));
        let style = Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position: at.min(), size: at.size(), ..Default::default() };
        ui.set_style(id, style);
        id
    });
    let asked = asked.collect();
    let state = Dialogs { compositor, module, asked };

    let mut t = Script::<Dialogs>::new("Dialogs");
    t.wait();
    t.run(|s| s.focus(1));
    t.check("the careful answer has the keyboard", |s| s.dialog(1).focused_button() == 2);
    t.press(Key::Left);
    t.check("the keys go through the answers", |s| s.dialog(1).focused_button() == 0);
    t.press(Key::Escape);
    t.check("Escape is the careful answer", |s| s.answer(1) == Some("Keep It"));
    t.run(|s| s.focus(0));
    t.press(Key::Enter);
    t.check("Enter is what most want", |s| s.answer(0) == Some("Save Both"));
    t.run(|s| s.focus(3));
    t.press(Key::PageDown);
    t.check("more text than there is room for scrolls", |s| s.dialog(3).scrolled() > 0.0);
    UiCheckScene::new(state, t)
}

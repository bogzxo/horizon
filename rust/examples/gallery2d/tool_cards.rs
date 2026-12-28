//! What stands beside the views of a tool (`tool-cards`): the form to publish with, steps with what is done of them, a card that floats
//! over a view, a color picker, a view with nothing in it yet, and a bar whose buttons say why they are off.
//!
//! Each gets what it shows from the program and says what somebody wants. Here the form publishes nothing and only shows what it
//! would look like: a press on its button goes through its three states.

use horizon::prelude::*;
use horizon_ui::EmptyState;
use horizon_ui::controls::{Tool, Toolbar};
use horizon_ui::dialogs::ColorPicker;
use horizon_ui::floating_card::FloatingCard;
use horizon_ui::look::{Family, Icon, Variant};
use horizon_ui::prelude::*;
use horizon_ui::publish::{
    Package, PackagePart, PublishButton, PublishCheck, PublishChoice, PublishEvent, PublishForm, PublishPlace, PublishRun, PublishStep, StepState,
};
use horizon_ui::steps_card::{Step, StepsCard};
use horizon_ui::theme::Tone;

use crate::{Control, GalleryScene};

const EDGE: f32 = 24.0;
const TOP: f32 = 64.0;
const FORM: Vec2 = Vec2::new(760.0, PublishForm::HEIGHT);
/// The width of the cards beside the form.
const CARD: f32 = 320.0;

pub struct ToolCards {
    ui: Ui,
    form: WidgetId,
    steps: WidgetId,
}

fn place(at: Vec2, size: Vec2) -> Style {
    Style { anchor: Origin::TopLeft, pivot: Some(Origin::TopLeft), position: at, size, ..Style::default() }
}

fn form() -> PublishForm {
    let mut form = PublishForm::new();
    form.set_project("Tide Table", "version 1.2");
    let place = |id: &str, name: &str, says: &str, end: &str| PublishPlace {
        id: id.to_owned(),
        name: name.to_owned(),
        says: says.to_owned(),
        end: end.to_owned(),
        refuses: false,
        button: format!("Publish for {name}"),
    };
    form.set_places(vec![
        place("windows", "Windows", "one folder with the program", "41 MB"),
        place("web", "the Browser", "a page with everything it needs", "12 MB"),
        PublishPlace { refuses: true, ..place("macos", "macOS", "an application", "needs a Mac") },
    ]);
    form.set_folder("D:\\Code\\TideTable\\dist");
    form.set_choices(vec![PublishChoice {
        id: "scripts".to_owned(),
        name: "Scripts".to_owned(),
        names: ["Compiled", "As Text"].map(str::to_owned).into(),
        chosen: 0,
        says: "The program starts faster, and nobody reads the scripts in it.".to_owned(),
    }]);
    let part = |name: &str, bytes: u64, says: &str, family| PackagePart { name: name.to_owned(), bytes, says: says.to_owned(), family };
    form.set_package(Package::Is {
        says: "41 MB, 23 files, 4 left out".to_owned(),
        parts: vec![
            part("Program", 28_000_000, "28 MB", Family::Script),
            part("Images", 9_000_000, "9 MB", Family::Material),
            part("Sounds", 4_000_000, "4 MB", Family::Sound),
        ],
    });
    form.set_checks(vec![
        PublishCheck { id: "tests".to_owned(), tone: Tone::Success, says: "All 14 tests pass".to_owned(), button: String::new() },
        PublishCheck { id: "icon".to_owned(), tone: Tone::Warning, says: "The program has no icon of its own".to_owned(), button: "Choose One".to_owned() },
    ]);
    form.set_hint("It took 18 s the last time");
    form
}

fn steps(at: usize) -> StepsCard {
    let steps = vec![
        Step::new("Open the script", "Double-click greeting.hor in the Explorer."),
        Step::new("Change the text", "Write another word between the quotes."),
        Step::new("Run it", "Press F5. What it says is in the terminal."),
    ];
    let mut card = StepsCard::new("Your First Program", steps);
    card.at = at;
    card.done = "That is a program of your own.".to_owned();
    card.button = if at < 3 { "Next" } else { "Begin Again" }.to_owned();
    card.variant = Variant::Secondary;
    card
}

impl ToolCards {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let form = ui.add(form());
        ui.set_style(form, place(vec2(EDGE, TOP), FORM));
        let beside = EDGE * 2.0 + FORM.x;
        let steps = ui.add(steps(1));
        ui.set_style(steps, place(vec2(beside, TOP), vec2(CARD, 230.0)));

        let picker = ColorPicker::new(Color::rgb8(0xE0, 0x8A, 0x3C));
        let there = [[0xE0, 0x8A, 0x3C], [0x3F, 0x6A, 0x7A], [0x6B, 0x4F, 0x5E], [0xF2, 0xE6, 0xCF]];
        let there = there.map(|[r, g, b]| Color::rgb8(r, g, b));
        let picker = ui.add(picker.with_original(Some(there[1])).with_swatches("In this file", there.to_vec()));
        ui.set_style(picker, place(vec2(beside, TOP + 230.0 + EDGE), vec2(CARD, 330.0)));

        let mut card = FloatingCard::new("Main");
        card.note = "Drawn from the text alone".to_owned();
        let card = ui.add(card);
        ui.set_style(card, place(vec2(beside + CARD + EDGE, TOP), vec2(CARD, 300.0)));
        let empty = EmptyState::new("files", "Nothing is open", "Open a file from the Explorer, or go to one by its name.");
        let empty = ui.add_child(card, empty.with_button("Go to File").with_button("New File"));
        ui.set_style(empty, Style { fill: Fill::Both, ..Style::default() });

        let bar = ui.add(Toolbar::new(vec![
            Tool::new("undo", "Undo").with_icon(Some(Icon::RESET)).with_tip("Take the last change back").with_keys("Ctrl+Z"),
            Tool::new("save", "Save").with_icon(Some(Icon::SAVE)).off_because("Nothing has changed since it was saved."),
            Tool::switch("live", "Live", true).with_tip("Show each change at once"),
        ]));
        ui.set_style(bar, place(vec2(beside + CARD + EDGE, TOP + 300.0 + EDGE), vec2(CARD, 32.0)));
        ui.set_focus(Some(form));
        Self { ui, form, steps }
    }

    fn form(&mut self) -> &mut PublishForm {
        self.ui.get_mut(self.form).expect("the form is there")
    }

    fn publish(&mut self) {
        let form = self.form();
        let step = |name: &str, state, end: &str| PublishStep { name: name.to_owned(), state, end: end.to_owned() };
        form.set_steps(vec![step("Tests", StepState::Done, "3 s"), step("Build", StepState::Runs, ""), step("Pack", StepState::Waits, "")]);
        form.set_run(PublishRun::Runs);
    }

    fn stop(&mut self) {
        let form = self.form();
        let step = |name: &str, end: &str| PublishStep { name: name.to_owned(), state: StepState::Done, end: end.to_owned() };
        form.set_steps(vec![step("Tests", "3 s"), step("Build", "11 s"), step("Pack", "2 s")]);
        form.set_run(PublishRun::Done {
            title: "Tide Table is published".to_owned(),
            says: "D:\\Code\\TideTable\\dist\\windows".to_owned(),
            buttons: vec![PublishButton { id: "folder".to_owned(), name: "Show in Folder".to_owned() }],
        });
    }
}

impl GalleryScene for ToolCards {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        self.ui.update(ctx.input, ctx.viewport, dt);
        let actions: Vec<_> = self.ui.drain_actions().collect();
        for (id, action) in actions {
            if id == self.steps && action == Action::Pressed {
                let at = self.ui.get::<StepsCard>(id).map_or(0, |card| card.at);
                if let Some(card) = self.ui.get_mut::<StepsCard>(id) {
                    *card = steps(if at < 3 { at + 1 } else { 0 });
                }
            }
        }
        for event in self.form().take_events() {
            match event {
                PublishEvent::Publish => self.publish(),
                PublishEvent::Stop => self.stop(),
                _ => {}
            }
        }
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [("Tab", "the next one"), ("Up / Down", "another place to publish for"), ("Enter", "publish, and stop it")]
            .into_iter()
            .map(|(input, action)| Control { input, action })
            .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}

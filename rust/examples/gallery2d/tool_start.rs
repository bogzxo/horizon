//! What a tool shows while nothing is open (`tool-start`): what can be done at the left, and at the right what somebody worked on
//! last, a large card for the last one.
//!
//! The page has what each thing does as a value of the program, which it gives back when it was pressed. Here these are plain words,
//! shown below the page. Tab goes from part to part, the arrow keys to the next one in their direction, Enter does it, and Delete
//! takes a card out of the list.

use std::sync::Arc;

use horizon::prelude::*;
use horizon_ui::look::{Family, Icon};
use horizon_ui::prelude::*;
use horizon_ui::start_page::{CodeExcerpt, StartArt, StartBrand, StartCard, StartLine, StartPage, StartSteps, StartView};

use crate::{Control, GalleryScene};

const FORGET: &str = "forget ";
const HIDE: &str = "hide the steps";
const CODE: [&str; 5] = ["fn tide(hour: f32) -> f32 {", "    let moon = (hour / 12.42).sin();", "    let sun = (hour / 12.0).sin();", "    1.8 * moon + 0.6 * sun", "}"];

fn line(icon: Icon, name: &str) -> StartLine<String> {
    StartLine::new(icon, name, name.to_owned())
}

fn card(name: &str, says: &str, art: StartArt) -> StartCard<String> {
    StartCard {
        name: name.to_owned(),
        says: says.to_owned(),
        says_large: format!("tide.rs, line 4, {says}"),
        button: "Open".to_owned(),
        art,
        tip: format!("C:/work/{name}"),
        does: format!("open {name}"),
        forget: Some(("Remove from Recent".to_owned(), format!("{FORGET}{name}"))),
    }
}

fn page() -> StartPage<String> {
    let code = CodeExcerpt { first: 0, lines: CODE.map(|line| (line.to_owned(), Vec::new())).into(), line: Some(3) };
    StartPage {
        brand: StartBrand { icon: None, name: "Har".to_owned(), name_end: "bor".to_owned(), version: "2.1".to_owned() },
        things: vec![
            line(Icon::FILE, "New File").with_keys("Ctrl+N".to_owned()),
            line(Icon::ADD, "New Project..."),
            line(Icon::FOLDER, "Open Folder...").with_keys("Ctrl+O".to_owned()),
        ],
        steps: Some(StartSteps {
            title: "First Steps".to_owned(),
            done: 1,
            of: 4,
            next: "Run a program".to_owned(),
            tip: "Prints the next high tide".to_owned(),
            does: "run a program".to_owned(),
            hide: Some(("Hide Getting Started".to_owned(), HIDE.to_owned())),
        }),
        more: vec![line(Icon::GEAR, "Settings")],
        cards: vec![
            card("tide-table", "2 h ago", StartArt::Code(Arc::new(code))),
            card("lighthouse", "yesterday", StartArt::Sign(Icon::MESH, Family::Model)),
            card("a project with a name that is longer than its card", "3 days ago", StartArt::Sign(Icon::FOLDER, Family::Other)),
            card("signals", "2 weeks ago", StartArt::Sign(Icon::FILE, Family::Script)),
        ],
        all: Some(line(Icon::FOLDER, "All 14 projects")),
        hint: "Drop a file or folder here to open it".to_owned(),
    }
}

pub struct ToolStart {
    ui: Ui,
    view: WidgetId,
    said: WidgetId,
}

impl ToolStart {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let mut view = StartView::<String>::default();
        view.show(page());
        let view = ui.add(view);
        let said = ui.add(Label::new("Press something"));
        ui.set_focus(Some(view));
        Self { ui, view, said }
    }

    fn take(&mut self) {
        let Some(view) = self.ui.get_mut::<StartView<String>>(self.view) else { return };
        let wanted = view.take();
        let Some(last) = wanted.last().cloned() else { return };
        let mut page = view.page().clone();
        for one in &wanted {
            page.cards.retain(|card| card.forget.as_ref().is_none_or(|(_, does)| does != one));
            if one == HIDE {
                page.steps = None;
            }
        }
        view.show(page);
        if let Some(said) = self.ui.get_mut::<Label>(self.said) {
            said.set_text(last);
        }
    }
}

impl GalleryScene for ToolStart {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let (edge, room) = (24.0, ctx.viewport);
        let (wide, high) = ((room.width - edge * 2.0).max(200.0), (room.height - 64.0 - 96.0).max(200.0));
        let place = |y: f32, high: f32| Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(edge, y),
            size: vec2(wide, high),
            ..Style::default()
        };
        self.ui.set_style(self.view, place(64.0, high));
        self.ui.set_style(self.said, place(64.0 + high, 24.0));
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        self.take();
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [("Arrow keys", "the next part in that direction"), ("Enter", "press it"), ("Delete", "take a card out of the list")]
            .into_iter()
            .map(|(input, action)| Control { input, action })
            .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}

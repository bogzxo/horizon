//! Every layout that calls the compositor beside the same one in the form of layouts. They make the same parts, in the
//! same places, that look the same.

use horizon_core::Rect;
use horizon_graphics::Canvas;
use horizon_input::InputState;
use horizon_ui::Ui;
use horizon_ui::layout_script::{Design, UiLayout, read};
use horizon_ui::panels::TabPanel;

macro_rules! pairs {
    ($($folder:literal $old:literal $new:literal)*) => {
        [$((
            concat!($folder, $old),
            include_str!(concat!("../../../../", $folder, $old, ".hor")),
            include_str!(concat!("../../../../", $folder, $new, ".layout.hor")),
        )),*]
    };
}

struct Shown {
    ui: Ui,
    layout: UiLayout,
}

impl Shown {
    fn new(source: &str) -> Self {
        let mut ui = Ui::new();
        let layout = UiLayout::load(&mut ui, source, "").unwrap_or_else(|error| panic!("{error}"));
        Self { ui, layout }
    }

    /// Everything about the parts with a name and the picture they make, after `steps` frames on a screen.
    fn seen(&mut self, screen: Rect, steps: usize) -> Vec<String> {
        let design = self.layout.design.map(|(size, fit)| Design { size, fit });
        let (scale, room) = design.map_or((1.0, screen), |design| design.on(screen));
        self.ui.set_scales(scale, 1.0);
        for _ in 0..steps {
            self.ui.update(&InputState::default(), room, 1.0 / 60.0);
        }
        let mut canvas = Canvas::new();
        canvas.set_pixel_scale(1.0);
        self.ui.draw(&mut canvas, scale);
        // Which widget drew what is told by a number that depends on how many there are.
        let mut seen = Canvas::render_snapshots([&canvas]).pop().unwrap();
        seen.retain(|record| !record.starts_with("quad_runs ") && !record.starts_with("image "));
        for (name, &id) in &self.layout.parts {
            let ui = &self.ui;
            // `page` is around what stood at the top of the old form.
            let around = ui.parent(id).and_then(|parent| ui.name(parent)).filter(|around| *around != "page");
            seen.push(format!(
                "{name} in {around:?} at {:?}, height {:?}, seen {}, layer {:?}, tip {:?}, name {:?}, children {}",
                ui.bounds(id),
                ui.z(id),
                ui.is_visible(id),
                ui.layer(id),
                ui.tooltip(id),
                ui.name(id),
                ui.children(id).map_or(0, <[_]>::len),
            ));
        }
        seen
    }
}

/// The words of a text and its numbers.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive([' ', '(', ')', ',', '[', ']', '{', '}']).map(|piece| piece.trim_end_matches([' ', '(', ')', ',', '[', ']', '{', '}']))
}

/// The same but for a colour of a layout, which the one form writes with a byte for every part.
fn alike(old: &str, new: &str) -> bool {
    pieces(old).count() == pieces(new).count()
        && pieces(old).zip(pieces(new)).all(|(old, new)| {
            old == new || matches!((old.parse::<f32>(), new.parse::<f32>()), (Ok(old), Ok(new)) if (old - new).abs() < 0.0041)
        })
}

#[test]
fn both_forms_of_a_layout_show_the_same() {
    let layouts = pairs!(
        "Horizon/Assets/uix/diagnostics/" "performance_card" "performance_card"
        "Horizon/Assets/uix/diagnostics/" "performance_pass" "performance_pass"
        "Horizon/Assets/uix/diagnostics/" "performance_pill" "performance_pill"
        "Horizon.Testing/Assets/examples/checks/ui/" "item" "item"
        "Horizon.Testing/Assets/examples/checks/ui/" "menu" "menu"
        "Horizon.Testing/Assets/examples/ui/" "dungeon_hud" "dungeon_hud"
        "Horizon.Testing/Assets/examples/ui/" "gallery" "gallery"
        "Horizon.Testing/Assets/examples/ui/" "gallery_row" "gallery_row"
        "Horizon.Testing/Assets/examples/ui/" "mate" "mate"
        "Horizon.Testing/Assets/examples/ui/" "settings" "settings"
        "Horizon.Testing/Assets/examples/ui/" "town_hud" "town_hud"
        "Horizon.Testing/Assets/examples/ui/" "village_hud" "village_hud"
        "samples/AcrylicBank/Assets/ui/" "bank" "bank"
        "samples/HelloDesktopApp/Assets/" "layout" "notes"
        "samples/SalesDashboard/Assets/ui/" "dashboard" "dashboard"
        "samples/SystemMonitor/Assets/ui/" "monitor" "monitor"
    );
    let mut wrong = String::new();
    for (path, old, new) in layouts {
        let (mut old, mut new) = (Shown::new(old), Shown::new(new));
        let mut say = |what: String| wrong.push_str(&format!("{path}: {what}\n"));
        new.layout.parts.remove("page");
        assert!(!old.layout.parts.is_empty(), "{path}");
        if old.layout.parts.keys().ne(new.layout.parts.keys()) {
            say(format!("parts {:?} and {:?}", old.layout.parts.keys(), new.layout.parts.keys()));
            continue;
        }
        if (old.layout.design, &old.layout.hidden_layers) != (new.layout.design, &new.layout.hidden_layers) {
            say("the screen or the hidden layers".into());
        }
        let events = |shown: &Shown| {
            let own = shown.layout.handlers.iter().map(|own| format!("{:?} {:?} {:?}", shown.ui.name(own.widget), own.event, own.handler));
            own.collect::<Vec<_>>()
        };
        if events(&old) != events(&new) {
            say(format!("events {:?} and {:?}", events(&old), events(&new)));
        }
        let tabs: Vec<_> = old.layout.parts.keys().filter(|name| read::<TabPanel>(&old.ui, old.layout.parts[*name]).is_some()).cloned().collect();
        for (width, height) in [(1280.0, 720.0), (1920.0, 1080.0), (700.0, 900.0)] {
            // The first frame is in the middle of what comes in moving.
            for (page, steps) in [(0, 3), (0, 120), (1, 120), (2, 120), (3, 120), (4, 120)] {
                if page > 0 && tabs.is_empty() {
                    continue;
                }
                for shown in [&mut old, &mut new] {
                    for name in &tabs {
                        shown.ui.get_mut::<TabPanel>(shown.layout.parts[name]).unwrap().select(page);
                    }
                }
                let screen = Rect::new(0.0, 0.0, width, height);
                let (old, new) = (old.seen(screen, steps), new.seen(screen, steps));
                if old.len() != new.len() {
                    say(format!("{width} x {height}, page {page}: {} and {} things", old.len(), new.len()));
                }
                for (old, new) in old.iter().zip(&new).filter(|(old, new)| !alike(old, new)).take(3) {
                    say(format!("{width} x {height}, page {page}:\n  {old}\n  {new}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

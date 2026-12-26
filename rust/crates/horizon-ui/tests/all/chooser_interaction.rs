use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, Key, MouseButton};
use horizon_layout::Style;
use horizon_ui::commands::{Choice, ChooserSearchResults};
use horizon_ui::menus::CommandPalette;
use horizon_ui::{Action, Ui, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);
const DT: f32 = 1.0 / 60.0;

struct Rig {
    ui: Ui,
    input: InputState,
    id: WidgetId,
    time: f64,
}
impl Rig {
    fn new(widget: impl horizon_ui::Widget, size: Vec2) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(widget);
        ui.set_style(
            id,
            Style {
                size,
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, DT);
        Self {
            ui,
            input,
            id,
            time: 0.0,
        }
    }
    fn step(&mut self, event: InputEvent) {
        self.input.end_frame();
        self.time += 0.02;
        self.input.push_at(self.time, event);
        self.ui.update(&self.input, SCREEN, DT);
    }
    fn key(&mut self, key: Key) {
        self.step(InputEvent::key(key, true));
        self.step(InputEvent::key(key, false));
    }
    fn text(&mut self, s: &str) {
        self.step(InputEvent::Text(s.to_owned()));
    }
    fn click(&mut self, at: Vec2) {
        self.step(InputEvent::moved(at));
        self.step(InputEvent::mouse(MouseButton::Left, true, at));
        self.step(InputEvent::mouse(MouseButton::Left, false, at));
    }
    fn actions(&mut self) -> Vec<Action> {
        self.ui.drain_actions().map(|(_, a)| a).collect()
    }
}

#[test]
fn no_match_submission_keeps_query_and_does_not_execute_stale_selection() {
    let p = CommandPalette::new("Pick", vec![Choice::from_legacy_written("Open")]);
    let mut rig = Rig::new(p, Vec2::new(500.0, 300.0));
    rig.ui.set_focus(Some(rig.id));
    rig.text("no-match");
    rig.key(Key::Enter);
    let acts = rig.actions();
    assert!(
        !acts
            .iter()
            .any(|a| matches!(a, Action::Command(_) | Action::Submitted(_))),
        "no-match submit must not execute stale selection"
    );
    let pal = rig.ui.get::<CommandPalette>(rig.id).unwrap();
    assert_eq!(pal.query(), "no-match", "query preserved");
}

#[test]
fn pending_async_search_enter_waits_and_does_not_pick_stale_result() {
    let mut p = CommandPalette::new("Go to All", vec![Choice::new("stale", "Earlier")]);
    let g = p.begin_search("simloop");
    let mut rig = Rig::new(p, Vec2::new(500.0, 300.0));
    rig.ui.set_focus(Some(rig.id));
    rig.key(Key::Enter); // pending
    let acts = rig.actions();
    assert!(
        !acts
            .iter()
            .any(|a| matches!(a, Action::Command(_) | Action::Submitted(_)))
    );
    // No second Enter. The original submission waits for this generation.
    let pal = rig.ui.get_mut::<CommandPalette>(rig.id).unwrap();
    assert!(pal.apply_search_results(ChooserSearchResults {
        generation: g,
        query: "simloop".into(),
        items: vec![Choice::from_legacy_written("SimulationLoop")]
    }));
    rig.input.end_frame();
    rig.ui.update(&rig.input, SCREEN, DT);
    let acts = rig.actions();
    assert_eq!(
        acts.iter()
            .filter(|a| matches!(a, Action::Submitted(_)))
            .count(),
        1
    );
    assert!(acts.iter().any(|a| matches!(a, Action::Submitted(id) if id.contains("SimulationLoop") || id == "SimulationLoop")));
}

#[test]
fn stale_disabled_results_cannot_be_selected() {
    let mut p = CommandPalette::new("Go", vec![Choice::new("old", "Earlier")]);
    let g = p.begin_search("new");
    assert!(p.selected().is_none());
    assert!(!p.apply_search_results(ChooserSearchResults {
        generation: g,
        query: "old".into(),
        items: vec![Choice::new("old", "Earlier")]
    }));
    p.set_choice_enabled("1", false);
    assert!(p.apply_search_results(ChooserSearchResults {
        generation: g,
        query: "new".into(),
        items: vec![
            Choice::new("1", "New File"),
            Choice::new("2", "New Project")
        ]
    }));
    assert_eq!(p.selected().unwrap().id, "2");
    let mut rig = Rig::new(p, Vec2::new(500., 300.));
    let at = rig.ui.bounds(rig.id).unwrap().min() + Vec2::new(20., 72.);
    rig.click(at);
    assert!(
        !rig.actions()
            .iter()
            .any(|a| matches!(a, Action::Submitted(_) | Action::Command(_)))
    );
    rig.key(Key::Enter);
    assert!(rig.actions().contains(&Action::Command(2)));
}

#[test]
fn base_updater_preserves_query_and_active_prefix() {
    let mut p = CommandPalette::new("Go", vec![Choice::new("seed", "Seed.cs")]);
    p.set_query("dawn");
    assert!(p.selected().is_none());
    p.update_base(
        vec![Choice::new("dawn", "DawnScene.cs")],
        Some("1 file".into()),
    );
    assert_eq!(p.query(), "dawn");
    assert_eq!(p.hint(), "1 file");
    assert_eq!(p.selected().unwrap().id, "dawn");
    p.set_prefix_items('>', vec![Choice::new("save", "Save")]);
    p.set_query(">sav");
    p.update_base(
        vec![Choice::new("program", "Program.cs")],
        Some("1 source".into()),
    );
    assert_eq!(p.selected().unwrap().id, "save");
    p.set_query("");
    assert_eq!(p.selected().unwrap().id, "program");
    p.close();
    p.update_base(vec![], Some("late".into()));
    assert_eq!(p.hint(), "1 source");
    assert!(p.selected().is_none());
}

#[test]
fn outside_press_cancels_palette_once_and_restores_focus() {
    let mut rig = Rig::new(CommandPalette::new("Go", vec![]), Vec2::new(500., 300.));
    let prior = rig.ui.add(horizon_ui::controls::Button::new("Workspace"));
    rig.ui.set_focus(Some(prior));
    rig.ui.set_modal(rig.id, true);
    rig.ui.update(&InputState::default(), SCREEN, DT);
    assert_eq!(rig.ui.focused(), Some(rig.id));
    rig.click(Vec2::splat(12.));
    assert_eq!(
        rig.actions()
            .iter()
            .filter(|a| matches!(a,Action::Custom(s) if s=="dismiss"))
            .count(),
        1
    );
    assert_eq!(rig.ui.focused(), Some(prior));
    assert!(!rig.ui.focusable_order().contains(&rig.id));
    rig.key(Key::Tab);
    assert_ne!(rig.ui.focused(), Some(rig.id));
}

#[test]
fn disabled_neighbors_and_page_navigation_use_the_same_rows_as_clicks() {
    let mut palette = CommandPalette::new(
        "Go",
        (0..20)
            .map(|i| Choice::new(i.to_string(), format!("Item {i:02}")))
            .collect(),
    );
    palette.set_choice_enabled("1", false);
    let mut rig = Rig::new(palette, Vec2::new(500., 180.));
    rig.ui.set_focus(Some(rig.id));
    rig.key(Key::Down);
    assert_eq!(
        rig.ui
            .get::<CommandPalette>(rig.id)
            .unwrap()
            .selected()
            .unwrap()
            .id,
        "2"
    );
    rig.key(Key::Up);
    assert_eq!(
        rig.ui
            .get::<CommandPalette>(rig.id)
            .unwrap()
            .selected()
            .unwrap()
            .id,
        "0"
    );
    rig.key(Key::PageDown);
    // The list begins 48 under the top, the box with the query is above it, and four whole rows of 26 fit in
    let at = rig.ui.bounds(rig.id).unwrap().min() + Vec2::new(20., 48. + 3.5 * 26.);
    rig.click(at);
    assert!(rig.actions().contains(&Action::Command(9)));
}

/// Three rows in a place for ten: what is below them isn't part of the list, neither to look at nor to press on.
#[test]
fn a_list_with_few_rows_is_only_as_tall_as_they_are() {
    let rows = ["Undo", "Redo", "Cut"].map(|name| Choice::new(name, name));
    let mut rig = Rig::new(CommandPalette::new("Edit", rows.to_vec()), Vec2::new(500., 400.));
    rig.ui.set_modal(rig.id, true);
    for _ in 0..60 {
        rig.ui.update(&InputState::default(), SCREEN, DT);
    }
    let corner = rig.ui.bounds(rig.id).unwrap().min();
    let list = rig.ui.get::<CommandPalette>(rig.id).unwrap();
    assert_eq!(list.shown().count(), 3);
    rig.click(corner + Vec2::new(200., 48. + 3. * 36. + 4.));
    assert_eq!(rig.actions(), [], "the lower edge belongs to the list");
    rig.click(corner + Vec2::new(200., 48. + 3. * 36. + 40.));
    assert!(rig.actions().contains(&Action::Custom("dismiss".into())));
}

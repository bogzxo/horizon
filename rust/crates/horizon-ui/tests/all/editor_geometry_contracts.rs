//! Source fixtures for CodeEditorPredictionTests, Pass4CodeEditorTests,
//! UICommandsContextTests, UIFileBrowserTests and UIInBetween.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, InputState, Modifiers};
use horizon_text::{TextEdit, TextPosition as P};
use horizon_ui::{
    EventCtx, Paint, Theme, Ui, Widget, commands::*, editor::CodeEditor,
    editor_services::InlayHint, file_browser::*,
};

fn edit(a: usize, b: usize, text: &str) -> TextEdit {
    TextEdit {
        start: P::new(0, a),
        end: P::new(0, b),
        text: text.into(),
    }
}
fn compose(editor: &mut CodeEditor, ctx: &mut EventCtx, text: &str) {
    editor.event(
        ctx,
        &Event {
            time: 0.,
            mouse: Vec2::ZERO,
            modifiers: Modifiers::default(),
            event: InputEvent::Composition {
                text: text.into(),
                cursor: Some(text.len()..text.len()),
            },
        },
    );
}

#[test]
fn preedit_wraps_without_committing_or_changing_undo() {
    let font = Font::mono();
    let bounds = Rect::new(0., 0., 220., 900.);
    let mut ctx = EventCtx::new(bounds, bounds, true, false, false, true, font.clone());
    let mut e = CodeEditor::new("abc tail\nnext");
    e.set_word_wrap(true);
    e.document_mut().move_to(P::new(0, 3), false);
    let next = P::new(1, 0);
    let before = e.position_screen_pos(bounds, &font, next).unwrap();
    let version = e.document().version();
    compose(&mut e, &mut ctx, &"e\u{301}x".repeat(44));
    let after = e.position_screen_pos(bounds, &font, next).unwrap();
    let caret = e.caret_screen_pos(bounds, &font).unwrap();
    assert!(after.y > before.y && caret.y > before.y && caret.x <= bounds.right());
    assert_eq!(e.document().text(), "abc tail\nnext");
    compose(&mut e, &mut ctx, "");
    assert_eq!(e.position_screen_pos(bounds, &font, next), Some(before));
    assert_eq!(e.document().version(), version);
}

#[test]
fn mixed_direction_hint_hits_keep_the_logical_anchor() {
    let font = Font::inter();
    let bounds = Rect::new(0., 0., 600., 160.);
    let mut e = CodeEditor::new("abc שלום xyz");
    let at = P::new(0, 4);
    e.services_mut().set_inlays(vec![InlayHint {
        position: at,
        label: "type".into(),
        padding_left: true,
        padding_right: true,
    }]);
    let pos = e.position_screen_pos(bounds, &font, at).unwrap();
    let (hit, affinity) = e.hit_position(bounds, &font, pos + Vec2::new(5., -3.));
    assert_eq!(hit, at);
    assert_eq!(affinity, horizon_graphics::Affinity::Downstream);
}

#[test]
fn full_replacement_preserves_an_unchanged_prediction_island() {
    let mut e = CodeEditor::new("aa target bb");
    assert!(e.set_prediction(vec![edit(3, 9, "new")], None));
    assert!(e.apply_shared_edits(&[edit(0, 12, "head\ntarget tail")]));
    assert_eq!(e.prediction_edits().unwrap()[0].start, P::new(1, 0));
    assert!(e.accept_prediction());
    assert_eq!(e.document().text(), "head\nnew tail");
    e.document_mut().undo();
    assert_eq!(e.document().text(), "head\ntarget tail");
    e.document_mut().undo();
    assert_eq!(e.document().text(), "aa target bb");
    assert!(e.set_prediction(vec![edit(3, 9, "new")], None));
    assert!(e.apply_shared_edits(&[edit(0, 12, "aa changed bb")]));
    assert!(e.prediction_edits().is_none());
}

#[test]
fn context_shortcuts_skip_hidden_and_disabled_bindings() {
    let mut registry = CommandRegistry::new();
    registry.declare_menu("Layout", &["group"]);
    registry.declare_menu("Go", &["open"]);
    registry.show_menu_when("Layout", false).unwrap();
    let group = registry
        .add_command("Layout/group", "Group", "Ctrl+G", "", KeyUse::Bound, false)
        .unwrap();
    let line = registry
        .add_command("Go/open", "Line", "Ctrl+G", "", KeyUse::Bound, false)
        .unwrap();
    for (show, enabled, winner) in [
        (false, true, line),
        (true, true, group),
        (true, false, line),
    ] {
        registry.show_menu_when("Layout", show).unwrap();
        let model = registry.build_menu_bar(|id| id != group || enabled, |_| false, |_| true);
        let result = registry.shortcuts_mut().resolve(
            parse_key_stroke("Ctrl+G").unwrap(),
            false,
            1.,
            |id| model.can_pick(id),
        );
        assert_eq!(result, ShortcutResolve::Command(winner));
    }
}

#[test]
fn multiple_open_returns_full_paths_once() {
    let mut fs = MemoryFileSystem::default();
    fs.add_dir("/docs");
    fs.add_file("/docs/a.txt", 2, None);
    fs.add_file("/docs/b.txt", 3, None);
    let mut browser = UIFileBrowser::in_memory(
        FileDialogRequest::open("Open", "/docs").with_multiple(true),
        fs,
    );
    for (name, toggle) in [("a.txt", false), ("b.txt", true)] {
        let i = browser
            .chooser()
            .entries()
            .iter()
            .position(|s| *s == name)
            .unwrap();
        assert!(browser.select_file(i, false, toggle));
    }
    browser.chooser_mut().accept().unwrap();
    assert_eq!(
        browser.take_outcome(),
        Some(UIFileDialogOutcome::PickedMany(vec![
            "/docs/a.txt".into(),
            "/docs/b.txt".into()
        ]))
    );
    assert_eq!(browser.take_outcome(), None);
    assert_eq!(browser.recent().items()[0], "/docs/b.txt");
}

#[derive(Default)]
struct Probe {
    theme: Option<Theme>,
    losses: usize,
    scales: (f32, f32),
}
impl Widget for Probe {
    fn scale_changed(&mut self, ui: f32, display: f32) {
        self.scales = (ui, display);
    }
    fn theme_changed(&mut self, theme: &Theme) {
        self.theme = Some(*theme);
    }
    fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
        assert!(self.theme.is_some());
        Vec2::splat(24.)
    }
    fn paint(&self, _: &mut Paint<'_>) {}
    fn focusable(&self) -> bool {
        true
    }
    fn event(&mut self, ctx: &mut EventCtx, e: &Event) {
        if matches!(e.event, InputEvent::Focus(false)) {
            self.losses += 1;
            ctx.focus();
        }
    }
}
#[test]
fn active_theme_precedes_measure_and_loss_cannot_reacquire_focus() {
    let mut ui = Ui::new();
    let a = ui.add(Probe::default());
    let b = ui.add(Probe::default());
    assert_eq!(ui.get::<Probe>(a).unwrap().theme, Some(ui.theme));
    ui.theme = Theme::light();
    ui.update(&InputState::default(), Rect::new(0., 0., 200., 180.), 0.);
    assert_eq!(ui.get::<Probe>(b).unwrap().theme, Some(Theme::light()));
    ui.set_keyboard_focus(Some(a));
    ui.set_keyboard_focus(Some(b));
    assert_eq!(ui.focused(), Some(b));
    assert_eq!(ui.get::<Probe>(a).unwrap().losses, 1);
}

#[test]
fn scale_changes_reach_existing_and_new_widgets() {
    let mut ui = Ui::new();
    let a = ui.add(Probe::default());
    ui.set_scales(1.5, 2.);
    let b = ui.add(Probe::default());
    for id in [a, b] {
        assert_eq!(ui.get::<Probe>(id).unwrap().scales, (1.5, 2.));
    }
    let generation = ui.generation();
    ui.set_scales(1.5, 2.);
    assert_eq!(generation, ui.generation());
    ui.set_scales(1.5, 1.);
    assert_ne!(generation, ui.generation());
    assert_eq!(ui.get::<Probe>(b).unwrap().scales, (1.5, 1.));
}

#[test]
fn recent_hidl_roundtrip_is_bounded_and_invalid_data_preserves_previous_items() {
    let mut list = UIRecentList::new(2);
    list.load_lines("first\n second \nfirst\nlast");
    let saved = list.to_hidl().unwrap();
    list.clear();
    list.load_hidl(&saved).unwrap();
    assert_eq!(list.items(), ["first", " second "]);
    assert!(list.load_hidl("recent = [1]").is_err());
    assert_eq!(list.items(), ["first", " second "]);
    let mut empty = UIRecentList::new(0);
    empty.load_hidl(&saved).unwrap();
    empty.remember("ignored");
    assert!(empty.items().is_empty());
}

#[test]
fn selected_row_click_toggles_but_a_click_outside_the_list_does_not() {
    use horizon_input::{MouseButton, Phase, Pointer};
    let mut fs = MemoryFileSystem::default();
    fs.add_dir("/docs");
    fs.add_file("/docs/item.txt", 1, None);
    let mut b = UIFileBrowser::in_memory(
        FileDialogRequest::open("Open", "/docs").with_multiple(true),
        fs,
    );
    let bounds = Rect::new(0., 0., 900., 660.);
    let mut ctx = EventCtx::new(bounds, bounds, true, false, false, true, Font::mono());
    let index = b
        .chooser()
        .entries()
        .iter()
        .position(|s| *s == "item.txt")
        .unwrap();
    assert!(b.select_file(index, false, false));
    let point = (0..660)
        .map(|y| Vec2::new(500., y as f32))
        .find(|&p| b.chooser().entry_at_point(bounds, p) == Some(index))
        .unwrap();
    let click = |browser: &mut UIFileBrowser, ctx: &mut EventCtx, point: Vec2, time: f64| {
        for phase in [Phase::Down, Phase::Up] {
            browser.event(
                ctx,
                &Event {
                    time,
                    mouse: point,
                    modifiers: Modifiers {
                        control: true,
                        super_key: true,
                        ..Default::default()
                    },
                    event: InputEvent::Pointer(Pointer::mouse(phase, point, MouseButton::Left)),
                },
            );
        }
    };
    let unrelated = Vec2::new(bounds.width / 2., 10.);
    assert!(b.chooser().entry_at_point(bounds, unrelated).is_none());
    click(&mut b, &mut ctx, unrelated, 1.);
    assert_eq!(b.selected_paths(), ["/docs/item.txt"]);
    click(&mut b, &mut ctx, point, 2.);
    assert!(b.selected_paths().is_empty());
}

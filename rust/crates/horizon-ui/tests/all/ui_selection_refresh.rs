use glam::Vec2;
use horizon_content::MemorySource;
use horizon_core::{Origin, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::{Direction, Layout, Style};
use horizon_ui::localization::{LocaleSnapshot, Localization};
use horizon_ui::{
    Action, Ui,
    containers::Group,
    controls::{Button, Label},
    panels::ScrollPanel,
};

const SCREEN: Rect = Rect::new(0., 0., 1000., 600.);
fn lang(entries: &str) -> LocaleSnapshot {
    let src = format!("let strings = {{ {entries} }};");
    let data = MemorySource::from_embedded(&[("lang/xx.hor", src.as_bytes())]).unwrap();
    let mut l = Localization::new();
    l.load_from_source(&data, "lang", "xx").unwrap();
    l.snapshot()
}
fn area(w: f32, h: f32) -> Style {
    Style {
        size: Vec2::new(w, h),
        anchor: Origin::TopLeft,
        pivot: Some(Origin::TopLeft),
        ..Default::default()
    }
}

#[test]
fn scroll_panel_selects_plain_and_markdown_without_child_chrome() {
    let mut ui = Ui::new();
    let mut panel = ScrollPanel::new();
    panel.selectable_text = true;
    let root = ui.add(panel);
    ui.set_style(root, area(500., 400.));
    let stack = ui.add_child(root, Group);
    ui.set_style(
        stack,
        Style {
            layout: Layout::Stack {
                direction: Direction::Vertical,
                spacing: 4.,
                stretch: true,
            },
            ..area(500., 300.)
        },
    );
    let mut first = Label::new("First **markdown** line").selectable();
    first.set_markdown(true);
    let a = ui.add_child(stack, first);
    let button = ui.add_child(stack, Button::new("Copy Button"));
    ui.add_child(button, Label::new("Nested button chrome").selectable());
    let b = ui.add_child(stack, Label::new("Second plain line").selectable());
    let hidden = ui.add_child(stack, Label::new("Hidden").selectable());
    ui.set_visible(hidden, false);
    let inner = ui.add_child(stack, ScrollPanel::new());
    ui.add_child(inner, Label::new("Nested view").selectable());
    ui.update(&InputState::default(), SCREEN, 0.);
    ui.select_all_text(root);
    assert!(ui.has_text_selection(root));
    assert_eq!(
        ui.scroll_selected_text(root),
        "First markdown line\nSecond plain line"
    );
    ui.clear_text_selection(root);
    assert!(!ui.has_text_selection(root));
    assert_eq!(ui.scroll_selected_text(root), "");
    for id in [a, b] {
        assert!(!ui.get::<Label>(id).unwrap().has_selection());
    }
}

#[test]
fn replacing_laid_out_label_matches_fresh_glyph_geometry() {
    let conflict = "exploration.json changed on disk since it was opened. Reload to take that version, or overwrite it with yours.";
    let render = |before: &str, after: &str, selected: bool| {
        let mut ui = Ui::new();
        let mut label = Label::new(before);
        label.wrap = true;
        label.selectable = selected;
        let id = ui.add(label);
        ui.set_style(id, area(240., 200.));
        ui.update(&InputState::default(), SCREEN, 0.);
        let label = ui.get_mut::<Label>(id).unwrap();
        if selected {
            label.select_all();
        }
        if before != after {
            label.set_text(after);
        }
        let mut c = Canvas::new();
        ui.draw(&mut c, 1.);
        let label = ui.get::<Label>(id).unwrap();
        (
            label.line_count(&ui.font, 240.),
            label.plain_text().to_owned(),
            label.selected_text(),
            c.quad_geometry().collect::<Vec<_>>(),
        )
    };
    for (old, new, selected) in [
        (conflict, "Reloaded from disk.", false),
        (conflict, "OK", true),
        (conflict, "", false),
        ("OK", conflict, false),
        ("ab\nc", "abcd", false),
        ("[b]Conflict[/b]", "Saved", false),
        ("Saved", "[b]Conflict[/b]", false),
    ] {
        assert_eq!(render(old, new, selected), render(new, new, selected));
    }
}

#[test]
fn localized_label_hit_before_next_paint_uses_current_text() {
    let mut ui = Ui::new();
    ui.set_strings(Some(lang(r#"status:"Conflict\nReload theirs""#)));
    let mut label = Label::new("@status").selectable();
    label.wrap = true;
    let id = ui.add(label);
    ui.set_style(id, area(240., 200.));
    ui.update(&InputState::default(), SCREEN, 0.);
    let b = ui.bounds(id).unwrap();
    assert!(ui.with_locale(|| ui.get::<Label>(id).unwrap().line_count(&ui.font, b.width)) > 1);
    ui.set_strings(Some(lang(r#"status:"OK""#)));
    ui.with_locale(|| {
        let l = ui.get::<Label>(id).unwrap();
        assert!(l.hit_test_char(&ui.font, b, b.min()) <= 2);
        assert_eq!(l.line_count(&ui.font, b.width), 1);
    });
}

#[test]
fn localized_popup_uses_current_width_and_original_command() {
    use horizon_ui::{
        commands::{MenuItemModel, MenuModel},
        menus::{ContextMenu, MenuBar},
    };
    let mut bar = MenuBar::new();
    bar.add_menu_title("@action");
    let mut model = MenuModel::new("File");
    let mut hidden = MenuItemModel::action(1, "Hidden");
    hidden.visible = false;
    model.add_item(hidden);
    model.add_item(MenuItemModel::action(719, "@action"));
    let mut menu = ContextMenu::new(model);
    menu.open_at(Vec2::splat(40.));
    let mut ui = Ui::new();
    let id = ui.add(menu);
    ui.set_style(id, area(800., 400.));
    ui.set_strings(Some(lang(r#"action:"&Go""#)));
    ui.update(&InputState::default(), SCREEN, 0.);
    let old = ui.with_locale(|| ui.overlay_rect(id).unwrap());
    let narrow = ui.with_locale(|| bar.ideal_width(&Font::mono()));
    ui.set_strings(Some(lang(
        r#"action:"Go to the &next location in this workspace""#,
    )));
    ui.update(&InputState::default(), SCREEN, 0.);
    let wide = ui.with_locale(|| bar.ideal_width(&Font::mono()));
    let popup = ui.with_locale(|| ui.overlay_rect(id).unwrap());
    ui.draw(&mut Canvas::new(), 1.);
    assert!(wide > narrow && popup.width > old.width);
    let mut input = InputState::default();
    input.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(popup.right() - 12., popup.center().y),
        MouseButton::Left,
    )));
    ui.update(&input, SCREEN, 0.);
    assert!(
        ui.drain_actions()
            .any(|(who, a)| who == id && matches!(a, Action::Command(719)))
    );
}

#[test]
fn dock_script_styles_and_live_metrics_round_trip() {
    use horizon_ui::{
        dock_widget::{DockChromeStyle, DockHost},
        layout_script::{LayoutOptions, ScriptedLayout, read},
    };
    let mut ui = Ui::new();
    let layout = ScriptedLayout::load(
        &mut ui,
        r#"
let dock = compositor.dock_workspace({chrome:"embedded", header_height:3, splitter_size:100});
let copy = compositor.dock_workspace({chrome:dock.chrome_style});
dock.chrome = "carded";
dock.header_height = 36;
dock.splitter_size = 7;
"#,
        "fixture",
        LayoutOptions::default(),
    )
    .unwrap();
    let copy = read::<DockHost>(&ui, layout.get("copy").unwrap()).unwrap();
    assert_eq!(copy.chrome_style(), DockChromeStyle::Embedded);
    let dock = read::<DockHost>(&ui, layout.get("dock").unwrap()).unwrap();
    assert_eq!(dock.chrome_style(), DockChromeStyle::Carded);
    assert_eq!(dock.header_height(), 36.);
    assert_eq!(dock.effective_splitter_size(), 7.);
}

#[test]
fn right_edge_of_minimap_stays_pinned_through_reflow() {
    use horizon_ui::{compositor::UiCompositor, editor::CodeEditor};
    let mut c = UiCompositor::new();
    let module = c.create_module();
    let ui = &mut c.module_mut(module).unwrap().ui;
    let id = ui.add(CodeEditor::new("let value = 123;\n".repeat(80)));
    ui.set_style(id, area(900., 500.));
    c.update(&InputState::default(), SCREEN, 0.016);
    let map = |c: &mut UiCompositor, t| {
        let frame = c.draw_retained_between(t);
        // Canvas keys include material and UV identity. Locate the first cell by
        // its initial bounds and keep the full key and rectangle for comparison.
        frame.layers[0]
            .quad_geometry()
            .find(|(_, r)| r.x > 750. && r.y == 4. && r.height == 2. && r.width < 80.)
            .expect("first minimap row")
    };
    let first = map(&mut c, 1.);
    let ui = &mut c.module_mut(module).unwrap().ui;
    let mut new = area(860., 460.);
    new.position.x = 40.;
    ui.set_style(id, new);
    c.update(&InputState::default(), SCREEN, 0.016);
    assert_eq!(map(&mut c, 0.5), first);
    assert_eq!(map(&mut c, 1.), first);
}

#[test]
fn retained_semantic_change_refreshes_minimap_before_another_tick() {
    use horizon_text::TextPosition;
    use horizon_ui::{
        compositor::UiCompositor,
        editor::CodeEditor,
        editor_services::{SemanticToken, SemanticTokenKind, TextRange},
    };
    let mut c = UiCompositor::new();
    let module = c.create_module();
    let ui = &mut c.module_mut(module).unwrap().ui;
    let id = ui.add(CodeEditor::new("target.SetValue(123);"));
    ui.set_style(id, area(820., 320.));
    c.update(&InputState::default(), SCREEN, 0.016);
    assert_eq!(c.draw_retained().repainted, 1);
    assert_eq!(c.draw_retained().repainted, 0);
    for tokens in [
        vec![SemanticToken {
            range: TextRange::new(TextPosition::new(0, 0), TextPosition::new(0, 6)),
            kind: SemanticTokenKind::Type,
        }],
        vec![],
    ] {
        c.module_mut(module)
            .unwrap()
            .ui
            .get_mut::<CodeEditor>(id)
            .unwrap()
            .services_mut()
            .set_semantic_tokens(tokens);
        assert_eq!(c.draw_retained().repainted, 1);
        assert_eq!(c.draw_retained().repainted, 0);
    }
}

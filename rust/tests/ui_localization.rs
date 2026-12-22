//! Public host-to-widget language switching, including retained scripted UI.
#![cfg(feature = "assets")]
use horizon::{
    content::{MemorySource, localization::Localization},
    prelude::*,
    ui::{
        Ui, WidgetId,
        compositor::UiCompositor,
        controls::{Label, TextBox},
        layout_script::{UiLayout, read},
        localization::current,
    },
};

// The English and French files authored in Horizon.Tests/Core/LocalisationTests.cs.
fn source() -> MemorySource {
    MemorySource::from_embedded(&[
        (
            "languages/en-gb.hor",
            br#"let strings = {
            main_menu: { quit: "Quit", welcome: "Hello {name}, {count} wins" },
            pause: { title: "PAUSED" }, quoted: "a \"quote\""
        };"# as &[u8],
        ),
        (
            "languages/fr-fr.hor",
            br#"let strings = { main_menu: { quit: "Quitter" } };"#,
        ),
        (
            "languages/other.hor",
            br#"let strings = { main_menu: { quit: "Exit" } };"#,
        ),
        (
            "languages/own.hor",
            br#"let strings = { pause: { title: "Stopped" } };"#,
        ),
    ])
    .unwrap()
}
/// These tests count letters by the quads that are drawn. Windows draws smoothed text in two passes, so a letter is
/// two quads there. In plain grey it is one everywhere.
fn one_quad_a_letter() {
    Font::set_smoothing(horizon::graphics::TextSmoothing::Grayscale);
}
fn locale(language: &str) -> Localization {
    let mut l = Localization::new();
    l.load(&source(), "languages", language).unwrap();
    l
}

struct Screen {
    ui: Ui,
    label: WidgetId,
    compositor: UiCompositor,
    script: WidgetId,
    painted: usize,
    quads: usize,
}
impl Screen {
    fn new() -> Self {
        let mut ui = Ui::new();
        let label = ui.add(Label::new("@main_menu.quit"));
        let mut compositor = UiCompositor::new();
        let id = compositor.create_module();
        let module = compositor.module_mut(id).unwrap();
        let layout = UiLayout::load(
            &mut module.ui,
            r#"let quit = compositor.label({ text: "@main_menu.quit" });"#,
            "screen.hor",
        )
        .unwrap();
        let script = layout.get("quit").unwrap();
        Self {
            ui,
            label,
            compositor,
            script,
            painted: 0,
            quads: 0,
        }
    }
    fn sizes(&self) -> (f32, f32) {
        let script_ui = &self.compositor.modules().next().unwrap().1.ui;
        assert_eq!(
            read::<Label>(script_ui, self.script).unwrap().text(),
            "@main_menu.quit"
        );
        assert_eq!(
            self.ui.get::<Label>(self.label).unwrap().text(),
            "@main_menu.quit"
        );
        (
            self.ui.bounds(self.label).unwrap().width,
            script_ui.bounds(self.script).unwrap().width,
        )
    }
}
impl Scene for Screen {
    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        c.update_ui(&mut self.ui, dt);
        c.update_compositor(&mut self.compositor, dt);
    }
    fn draw(&mut self, _: &mut SceneContext<'_>, f: &mut Frame) {
        f.draw_ui(&mut self.ui);
        self.quads = f.ui_canvas.len();
        self.painted = f.draw_compositor(&mut self.compositor);
    }
}
#[test]
fn host_switches_measured_and_painted_programmatic_and_scripted_keys() {
    one_quad_a_letter();
    let mut engine = GameEngine::default();
    engine.resources.insert(locale("en-gb"));
    engine.start(Screen::new());
    let en = engine.tick(0.016).ui_canvas.len();
    let scene = engine.scenes.active::<Screen>().unwrap();
    assert_eq!(scene.quads, 4);
    assert_eq!(en, 8);
    let widths = scene.sizes();
    engine.tick(0.016);
    assert_eq!(engine.scenes.active::<Screen>().unwrap().painted, 0);
    engine
        .resources
        .get_mut::<Localization>()
        .unwrap()
        .load(&source(), "languages", "fr-fr")
        .unwrap();
    assert_eq!(engine.tick(0.016).ui_canvas.len(), 14);
    let scene = engine.scenes.active::<Screen>().unwrap();
    let fr = scene.sizes();
    assert!(fr.0 > widths.0 && fr.1 > widths.1, "{fr:?} vs {widths:?}");
    assert_eq!(scene.painted, 1);
    assert_eq!(current().resolve_text("@main_menu.quit"), "@main_menu.quit");
    engine.resources.insert(locale("en-gb"));
    assert_eq!(engine.tick(0.016).ui_canvas.len(), en);
    assert_eq!(engine.scenes.active::<Screen>().unwrap().sizes(), widths);
}

#[test]
fn retained_fixed_bounds_invalidate_on_independent_equal_generation_and_override() {
    let en = locale("en-gb").snapshot();
    let other = locale("other").snapshot();
    assert_eq!(en.generation(), other.generation());
    let mut c = UiCompositor::new();
    let id = c.create_module();
    let ui = &mut c.module_mut(id).unwrap().ui;
    let label = ui.add(Label::new("@main_menu.quit"));
    ui.set_style(
        label,
        horizon::layout::Style {
            size: vec2(140., 40.),
            ..Default::default()
        },
    );
    c.set_locale(Some(en.clone()));
    c.set_strings(Some(locale("own").snapshot()));
    assert_eq!(c.resolve_text("@pause.title"), "Stopped");
    assert_eq!(c.resolve_text("@main_menu.quit"), "Quit");
    assert_eq!(c.resolve_text("@@pause.title"), "@pause.title");
    assert_eq!(c.resolve_text("@missing"), "@missing");
    assert_eq!(
        en.format("main_menu.welcome", &[("name", &"Ryu"), ("count", &3)]),
        "Hello Ryu, 3 wins"
    );
    c.update(&InputState::default(), Rect::new(0., 0., 400., 300.), 0.);
    assert_eq!(c.draw_retained().repainted, 1);
    c.set_locale(Some(en));
    assert_eq!(c.draw_retained().repainted, 0);
    c.set_locale(Some(other));
    assert!(c.module_needs_repaint(id));
    assert_eq!(c.draw_retained().repainted, 1);
    assert_eq!(c.resolve_text("@main_menu.quit"), "Exit");
    let mut ui = Ui::new();
    ui.set_locale(Some(locale("fr-fr").snapshot()));
    let field = ui.add(TextBox::new("@main_menu.quit"));
    ui.update(&InputState::default(), Rect::new(0., 0., 400., 300.), 0.);
    ui.draw(&mut Canvas::new(), 1.);
    assert_eq!(ui.get::<TextBox>(field).unwrap().text(), "@main_menu.quit");
    ui.set_strings(Some(locale("own").snapshot()));
    ui.with_locale(|| {
        assert_eq!(current().resolve_text("@pause.title"), "Stopped");
        assert_eq!(current().resolve_text("@main_menu.quit"), "Quitter");
        assert_eq!(
            current().resolve_text("@@main_menu.quit"),
            "@main_menu.quit"
        );
    });
    assert_eq!(current().resolve_text("@pause.title"), "@pause.title");
}

#[test]
fn switched_language_reaches_a_drawn_but_suspended_layer() {
    one_quad_a_letter();
    struct Overlay;
    impl Scene for Overlay {}
    let mut engine = GameEngine::default();
    engine.resources.insert(locale("en-gb"));
    engine.start(Screen::new());
    assert_eq!(engine.tick(0.016).ui_canvas.len(), 8);
    engine.scenes.commands.push(Overlay, SceneBelow::Drawn);
    engine.tick(0.016);
    assert!(engine.scenes.active::<Overlay>().is_some());
    engine.resources.insert(locale("fr-fr"));
    assert_eq!(engine.tick(0.016).ui_canvas.len(), 14);
    engine.scenes.commands.pop();
    engine.tick(0.016);
    assert!(engine.scenes.active::<Screen>().is_some());
}

#[test]
fn nested_views_follow_parent_and_keep_overrides_local() {
    one_quad_a_letter();
    use horizon::ui::{Paint, Widget};
    use std::cell::RefCell;
    struct Child(RefCell<Ui>);
    impl Widget for Child {
        fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
            vec2(200., 60.)
        }
        fn paint(&self, p: &mut Paint<'_>) {
            let mut child = self.0.borrow_mut();
            child.update(&InputState::default(), p.bounds, 0.);
            child.draw(p.canvas, p.scale);
            assert_eq!(current().resolve_text("@pause.title"), "PAUSED");
        }
    }
    let mut inner = Ui::new();
    inner.set_strings(Some(locale("own").snapshot()));
    inner.add(Label::new("@pause.title"));
    inner.add(Label::new("@main_menu.quit"));
    UiLayout::load(
        &mut inner,
        r#"let literal = compositor.label({ text: "@@pause.title", dim: true });"#,
        "nested.hor",
    )
    .unwrap();
    let mut ui = Ui::new();
    ui.add(Child(RefCell::new(inner)));
    ui.set_strings(Some(locale("en-gb").snapshot()));
    ui.set_locale(Some(locale("fr-fr").snapshot()));
    ui.update(&InputState::default(), Rect::new(0., 0., 400., 300.), 0.);
    let mut canvas = Canvas::new();
    ui.draw(&mut canvas, 1.);
    // The decorated child must display exactly one '@', even though both scopes have the key.
    assert_eq!(canvas.len(), "StoppedQuitter@pause.title".len());
    assert_eq!(current().resolve_text("@pause.title"), "@pause.title");
}

#[test]
fn pinned_tooltip_switches_without_reauthoring_the_key() {
    let mut c = UiCompositor::new();
    let module = c.create_module();
    let label = c.module_mut(module).unwrap().ui.add(Label::new("button"));
    c.set_locale(Some(locale("en-gb").snapshot()));
    let bounds = Rect::new(0., 0., 600., 300.);
    c.update(&InputState::default(), bounds, 0.);
    c.pin_tooltip(module, label, "@main_menu.quit", vec2(596., 50.));
    c.update(&InputState::default(), bounds, 0.1);
    c.draw_retained();
    assert_eq!(c.tooltip_text(), Some("Quit"));
    let english = c.tooltip_area().unwrap();
    c.set_locale(Some(locale("fr-fr").snapshot()));
    c.draw_retained();
    assert_eq!(c.tooltip_text(), Some("Quitter"));
    let french = c.tooltip_area().unwrap();
    assert!(french.width > english.width && french.x < english.x);
    assert!(french.right() <= bounds.right());
}

#[test]
fn transferred_ui_uses_its_new_host_language_without_retaining_old_text() {
    one_quad_a_letter();
    use horizon::secondary::UiScene;
    let mut ui = Ui::new();
    ui.add(Label::new("@main_menu.quit"));
    let mut host = GameEngine::default();
    host.resources.insert(locale("fr-fr"));
    host.start(UiScene::new(ui));
    assert_eq!(host.tick(0.016).ui_canvas.len(), 7);
    let ui = host
        .scenes
        .active_mut::<UiScene>()
        .unwrap()
        .take_ui()
        .unwrap();
    let mut parent = GameEngine::default();
    parent.resources.insert(locale("en-gb"));
    parent.start(UiScene::new(ui));
    assert_eq!(parent.tick(0.016).ui_canvas.len(), 4);
}

#[test]
fn hover_and_lifted_hold_resolve_source_once() {
    use horizon::input::{Phase, Pointer};
    for touch in [false, true] {
        let mut c = UiCompositor::new();
        c.tooltip_delay = 0.;
        c.long_press_time = 0.1;
        c.set_locale(Some(locale("en-gb").snapshot()));
        let id = c.create_module();
        let ui = &mut c.module_mut(id).unwrap().ui;
        let label = ui.add(Label::new("help"));
        let source = if touch {
            "@@main_menu.quit"
        } else {
            "@main_menu.quit"
        };
        ui.set_tooltip(label, Some(source));
        let mut input = InputState::default();
        let screen = Rect::new(0., 0., 640., 480.);
        c.update(&input, screen, 0.);
        let at = c.module(id).unwrap().ui.bounds(label).unwrap().center();
        let first = if touch {
            Pointer::touch(1, Phase::Down, at, 1.)
        } else {
            Pointer::mouse(Phase::Move, at, MouseButton::Left)
        };
        input.push(InputEvent::Pointer(first));
        c.update(&input, screen, 0.01);
        input.end_frame();
        c.update(&input, screen, 0.2);
        if touch {
            input.push(InputEvent::Pointer(Pointer::touch(1, Phase::Up, at, 0.)));
            c.update(&input, screen, 0.01);
            assert!(c.is_tooltip_pinned(id, label));
        }
        assert_eq!(c.tooltip_of(id, label), Some(source));
        assert_eq!(
            c.tooltip_text(),
            Some(if touch { "@main_menu.quit" } else { "Quit" })
        );
        c.draw_retained();
        assert!(c.tooltip_area().is_some());
    }
}

#[test]
fn localized_wrapping_uses_content_box_on_each_auto_axis() {
    use horizon::ui::Widget;
    let source = MemorySource::from_embedded(&[
        (
            "languages/en-gb.hor",
            br#"let strings = { text: "Go" };"# as &[u8],
        ),
        (
            "languages/fr-fr.hor",
            br#"let strings = { text: "Ouvrir le fichier dans une nouvelle fenetre" };"#,
        ),
    ])
    .unwrap();
    let mut ui = Ui::new();
    let mut strings = Localization::new();
    let wrapped = |text: &str| {
        let mut label = Label::new(text);
        label.wrap = true;
        label
    };
    let padding = Insets::symmetric(25., 4.);
    struct Framed;
    impl Widget for Framed {
        fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
            Vec2::ZERO
        }
        fn child_insets(&self) -> Insets {
            Insets::symmetric(10., 2.)
        }
        fn paint(&self, _: &mut horizon::ui::Paint<'_>) {}
    }
    let parent = ui.add(Framed);
    let child = ui.add_child(parent, wrapped("@text"));
    let direct = ui.add(wrapped("@text"));
    for id in [parent, direct] {
        ui.style_mut(id).unwrap().padding = padding;
    }
    ui.style_mut(parent).unwrap().padding = Insets::symmetric(15., 2.);
    for (outer, min, max) in [
        (vec2(130., 0.), Vec2::ZERO, Vec2::ZERO),
        (vec2(0., 0.), Vec2::ZERO, Vec2::ZERO),
        (vec2(0., 140.), Vec2::ZERO, Vec2::ZERO),
        (vec2(130., 140.), Vec2::ZERO, Vec2::ZERO),
        (vec2(220., 0.), Vec2::ZERO, vec2(130., 0.)),
        (Vec2::ZERO, Vec2::ZERO, vec2(130., 60.)),
        (Vec2::ZERO, vec2(240., 32.), Vec2::ZERO),
        (vec2(70., 0.), vec2(180., 0.), Vec2::ZERO),
    ] {
        for id in [parent, direct] {
            let style = ui.style_mut(id).unwrap();
            style.size = outer;
            style.min = min;
            style.max = max;
        }
        let max = vec2(
            if max.x > 0. { max.x } else { f32::INFINITY },
            if max.y > 0. { max.y } else { f32::INFINITY },
        );
        for (language, text) in [
            ("en-gb", "Go"),
            ("fr-fr", "Ouvrir le fichier dans une nouvelle fenetre"),
        ] {
            strings.load(&source, "languages", language).unwrap();
            ui.set_locale(Some(strings.snapshot()));
            ui.update(&InputState::default(), Rect::new(0., 0., 180., 400.), 0.);
            let width = (if outer.x > 0. { outer.x } else { 180. })
                .max(min.x)
                .min(max.x);
            let intrinsic = wrapped(text).measure(&ui.font, vec2(width - 50., 392.));
            let expected = vec2(
                if outer.x > 0. {
                    outer.x
                } else {
                    intrinsic.x + 50.
                },
                if outer.y > 0. {
                    outer.y
                } else {
                    intrinsic.y + 8.
                },
            );
            let expected = expected.max(min).min(max);
            assert_eq!(ui.bounds(direct).unwrap().size(), expected);
            assert_eq!(ui.bounds(parent).unwrap().size(), expected);
            assert_eq!(ui.bounds(child).unwrap().height, intrinsic.y);
        }
    }
}

#[test]
fn centered_offsets_enlarge_only_automatic_overlay_groups() {
    use horizon::ui::{containers::Group, panels::Panel};
    let mut ui = Ui::new();
    let group = ui.add(Group);
    let panel = ui.add(Panel::new());
    for id in [group, panel] {
        let label = ui.add_child(id, Label::new("@main_menu.quit"));
        let s = ui.style_mut(label).unwrap();
        s.anchor = Origin::Center;
        s.position = vec2(-12., 9.);
    }
    for locale in [locale("en-gb"), locale("fr-fr")] {
        ui.set_locale(Some(locale.snapshot()));
        ui.update(&InputState::default(), Rect::new(0., 0., 600., 400.), 0.);
        assert_eq!(
            ui.bounds(group).unwrap().size(),
            ui.bounds(panel).unwrap().size() + vec2(24., 18.)
        );
    }
    ui.style_mut(group).unwrap().size = vec2(40., 20.);
    ui.update(&InputState::default(), Rect::new(0., 0., 600., 400.), 0.);
    assert_eq!(ui.bounds(group).unwrap().size(), vec2(40., 20.));
}

#[test]
fn nested_window_title_actions_resolve_once() {
    use horizon::{
        input::{Phase, Pointer},
        ui::{containers::Group, panels::WindowPanel},
    };
    for key in ["@main_menu.quit", "@@main_menu.quit"] {
        let mut c = UiCompositor::new();
        c.tooltip_delay = 0.;
        let id = c.create_module();
        let ui = &mut c.module_mut(id).unwrap().ui;
        let group = ui.add(Group);
        let mut window = WindowPanel::new("@pause.title");
        window.add_title_action('?', key, 1);
        let child = ui.add_child(group, window);
        ui.style_mut(child).unwrap().size = vec2(320., 160.);
        let mut input = InputState::default();
        let bounds = Rect::new(0., 0., 500., 300.);
        for (lang, expected) in [("en-gb", "Quit"), ("fr-fr", "Quitter")] {
            c.set_locale(Some(locale(lang).snapshot()));
            c.update(&input, bounds, 0.);
            let ui = &c.module(id).unwrap().ui;
            let at = ui
                .get::<WindowPanel>(child)
                .unwrap()
                .action_bounds(ui.bounds(child).unwrap(), 0)
                .center();
            input.push(InputEvent::Pointer(Pointer::mouse(
                Phase::Move,
                at,
                MouseButton::Left,
            )));
            c.update(&input, bounds, 0.01);
            input.end_frame();
            c.update(&input, bounds, 0.2);
            c.draw_retained();
            let shown = if key.starts_with("@@") {
                "@main_menu.quit"
            } else {
                expected
            };
            assert_eq!(c.tooltip_of(id, child), Some(key));
            assert_eq!(
                c.module(id).unwrap().ui.hovered_tooltip(),
                Some((child, shown))
            );
            assert_eq!(c.tooltip_text(), Some(shown));
        }
    }
}

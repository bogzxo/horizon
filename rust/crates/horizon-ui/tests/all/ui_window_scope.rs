use glam::Vec2;
use horizon_content::{Localization, MemorySource};
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font, UiHdr};
use horizon_input::InputState;
use horizon_layout::Style;
use horizon_ui::compositor::{UiCompositor, UiModule};
use horizon_ui::display::{GlowBloom, GlowField};
use horizon_ui::panels::{Panel, WindowPanel};
use horizon_ui::{Paint, SurfaceContext, Ui, Widget};
use std::cell::Cell;
use std::rc::Rc;

const SCREEN: Rect = Rect::new(0., 0., 800., 600.);

fn glow() -> GlowField {
    let mut field = GlowField::new();
    field.size = Vec2::splat(100.);
    field.blooms.push(GlowBloom {
        at: Vec2::splat(0.5),
        reach: 0.45,
        color: Color::rgba(1., 0.5, 0., 0.7),
    });
    field
}

#[test]
fn warmed_windows_follow_nested_headroom_and_reuse_unchanged_frames() {
    let make = || {
        let mut host = UiCompositor::new();
        let mut module = UiModule::new();
        module.ui.add(glow());
        let id = host.add_module(module);
        host.update(&InputState::default(), SCREEN, 0.016);
        (host, id)
    };
    let (mut a, id) = make();
    let (mut b, _) = make();
    assert_eq!(a.draw_retained().repainted, 1);
    assert_eq!(a.draw_retained().repainted, 0);
    let mut g = glow();
    let sdr = g.revision(SCREEN);
    UiHdr::with_headroom(3., || {
        assert!(a.module_needs_repaint(id));
        assert_ne!(sdr, g.revision(SCREEN));
        let frame = a.draw_retained();
        assert_eq!(frame.repainted, 1);
        assert!(frame.layers[0].mesh_vertex_count() > 0);
        UiHdr::with_headroom(1., || {
            assert_eq!(b.draw_retained().repainted, 1);
            assert_eq!(b.draw_retained().repainted, 0);
        });
        assert_eq!(a.draw_retained().repainted, 0);
    });
    assert_eq!(a.draw_retained().repainted, 1);
    assert_eq!(b.draw_retained().repainted, 0);
    g.veil = Color::BLACK;
    assert_eq!(
        g.revision(SCREEN),
        UiHdr::with_headroom(3., || g.revision(SCREEN))
    );
}

struct Probe(Rc<Cell<Option<SurfaceContext>>>);
impl Widget for Probe {
    fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
        Vec2::splat(20.)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        self.0.set(SurfaceContext::current());
        ctx.canvas.fill_rect(ctx.bounds, Color::WHITE);
    }
}

#[test]
fn group_inherits_panel_and_siblings_do_not_leak() {
    let mut ui = Ui::new();
    let outer = ui.add(Panel::new().with_color(Color::WHITE).with_radius(7.));
    let group = ui.add_child(outer, Panel::new());
    let seen = Rc::new(Cell::new(None));
    let child = ui.add_child(group, Probe(seen.clone()));
    let sibling = Rc::new(Cell::new(None));
    ui.add(Probe(sibling.clone()));
    ui.update(&InputState::default(), SCREEN, 0.016);
    ui.draw(&mut Canvas::new(), 1.);
    let surface = seen.get().unwrap();
    assert_eq!(surface.radius, 7.);
    assert!(surface.prefers_embedded_chrome());
    assert_eq!(ui.surface_context(child), Some(surface));
    assert_eq!(sibling.get(), None);
    assert_eq!(SurfaceContext::current(), None);
}

#[test]
fn reversing_a_window_preserves_opacity_and_disables_leaving_descendants() {
    let mut ui = Ui::new();
    let w = ui.add(WindowPanel::new("Window").with_entrance());
    ui.set_style(
        w,
        Style {
            size: Vec2::new(350., 250.),
            ..Default::default()
        },
    );
    let child = ui.add_child(w, Panel::new().with_color(Color::WHITE));
    ui.set_style(
        child,
        Style {
            size: Vec2::splat(50.),
            ..Default::default()
        },
    );
    let input = InputState::default();
    ui.update(&input, SCREEN, 0.05);
    let point = ui.bounds(child).unwrap().center();
    assert_eq!(ui.hit_test(point), Some(child));
    let win = ui.get_mut::<WindowPanel>(w).unwrap();
    let entering = win.presence();
    assert!(entering > 0. && entering < 1.);
    win.close();
    assert_eq!(win.presence(), entering);
    assert!(ui.hit_test(point).is_none());
    ui.update(&input, SCREEN, 0.03);
    let win = ui.get_mut::<WindowPanel>(w).unwrap();
    let leaving = win.presence();
    win.open();
    assert_eq!(win.presence(), leaving);
    for _ in 0..120 {
        ui.update(&input, SCREEN, 0.016);
    }
    assert!(!ui.get::<WindowPanel>(w).unwrap().is_animating());
    assert_eq!(ui.hit_test(point), Some(child));
}

#[test]
fn pinned_action_re_resolves_module_strings_without_replacing_the_key() {
    let mut host = UiCompositor::new();
    let mut module = UiModule::new();
    let mut window = WindowPanel::new("Document");
    window.add_title_action('+', "@hint", 3);
    let id = module.ui.add(window);
    let m = host.add_module(module);
    host.update(&InputState::default(), SCREEN, 0.016);
    host.pin_tooltip(m, id, "@hint", Vec2::splat(100.));
    let mut widths = Vec::new();
    for label in ["Go", "Go to another document"] {
        let text = format!(r#"let strings = {{ hint: "{label}" }};"#);
        let source = MemorySource::from_embedded(&[("lang/xx.hor", text.as_bytes())]).unwrap();
        let mut lang = Localization::new();
        lang.load_from_source(&source, "lang", "xx").unwrap();
        host.module_mut(m)
            .unwrap()
            .ui
            .set_strings(Some(lang.snapshot()));
        host.update(&InputState::default(), SCREEN, 0.016);
        host.draw_retained();
        assert_eq!(host.tooltip_text(), Some(label));
        widths.push(host.tooltip_area().unwrap().width);
    }
    assert!(widths[1] > widths[0]);
}

/// The letters of a tooltip were scaled twice, so at 200 % each was made at twice its size and squeezed into its place.
#[test]
fn the_letters_of_a_tooltip_are_as_sharp_as_the_others_on_a_dense_screen() {
    // One pixel of a letter for one of the screen: no quad of a letter is a part of a pixel wide or high then.
    for scale in [1.0, 1.5, 2.0] {
        let mut host = UiCompositor::new();
        host.scale = scale;
        let mut module = UiModule::new();
        let id = module.ui.add(WindowPanel::new("Document"));
        let m = host.add_module(module);
        host.update(&InputState::default(), SCREEN, 0.016);
        host.pin_tooltip(m, id, "models/burpee.glb", Vec2::splat(100.));
        (0..60).for_each(|_| _ = host.update(&InputState::default(), SCREEN, 0.016));
        let quads = |host: &mut UiCompositor| {
            let mut canvas = Canvas::new();
            host.draw(&mut canvas);
            canvas.quad_geometry().map(|(_, quad)| quad).collect::<Vec<_>>()
        };
        let with = quads(&mut host);
        let area = host.tooltip_area().expect("the tooltip is up");
        let inside = |quad: &&Rect| quad.x > area.x + 2.0 && quad.right() < area.right() - 2.0;
        let of_a_letter = |quad: &&Rect| inside(quad) && quad.y > area.y + 4.0 && quad.bottom() < area.bottom() - 4.0;
        let letters: Vec<_> = with.iter().filter(of_a_letter).collect();
        assert!(letters.len() >= 16, "{} letters at {scale}", letters.len());
        for letter in letters {
            for side in [letter.width, letter.height] {
                assert!((side - side.round()).abs() < 0.01, "a letter of {side} pixels at {scale}");
            }
        }
    }
}

#[test]
fn scripted_release_then_removal_restores_the_nested_focus_stack() {
    use horizon_ui::controls::Button;
    let mut ui = Ui::new();
    let first = ui.add(Button::new("Edit"));
    ui.set_focus(Some(first));
    let a = ui.add(Panel::new());
    let inside = ui.add_child(a, Button::new("Open"));
    ui.set_modal(a, true);
    assert_eq!(ui.focused(), Some(inside));
    let b = ui.add(Panel::new());
    let confirm = ui.add_child(b, Button::new("Confirm"));
    ui.set_modal(b, true);
    assert_eq!(ui.focused(), Some(confirm));
    ui.set_modal(b, false);
    ui.remove(b);
    assert_eq!(ui.focused(), Some(inside));
    ui.set_modal(a, false);
    ui.remove(a);
    assert_eq!(ui.focused(), Some(first));
}

#[test]
fn glow_field_only_boosts_bloom_rgb() {
    use horizon_graphics::{Draw2D, DrawList, UiHdr};
    let mut glow = GlowField::new();
    glow.base = Color::rgba(0.125, 0.25, 0.375, 1.);
    glow.veil = Color::rgba(0.25, 0., 0., 0.125);
    glow.hole = None;
    glow.blooms = vec![GlowBloom {
        at: Vec2::splat(0.5),
        reach: 0.25,
        color: Color::rgba(1., 0.5, 0.25, 0.5),
    }];
    let bounds = Rect::new(0., 0., 64., 64.);
    for (h, expected) in [
        (1., Color::rgba(1., 0.5, 0.25, 0.5)),
        (3., Color::rgba(1.75, 0.875, 0.4375, 0.5)),
    ] {
        let actual = UiHdr::with_headroom(h, || DrawList::record(|d| glow.paint_into(d, bounds)));
        let reference = DrawList::record(|d| {
            d.clipped(bounds, |d| {
                d.fill_rect(bounds, glow.base);
                d.soft_disc(Vec2::splat(32.), 0., 16., expected);
                d.fill_rect(bounds, glow.veil);
            })
        });
        assert!(!actual.is_empty());
        // Negative control catches loss of extended RGB in the record/diff path itself.
        if h > 1. {
            let sdr = UiHdr::with_headroom(1., || DrawList::record(|d| glow.paint_into(d, bounds)));
            assert!(actual.first_difference(&sdr).is_some());
        }
        assert_eq!(actual.first_difference(&reference), None, "headroom {h}");
    }
}
#[test]
fn retained_manual_context_resamples_headroom_and_distinguishes_extended_rgb() {
    use horizon_graphics::{Draw2D, DrawList};
    use horizon_ui::draw_list::{PaintContext, RetainedPaint, Reuse};
    let context = PaintContext::new(SCREEN, 1.);
    let mut cache = RetainedPaint::new();
    let mut draw = |h, context: &PaintContext, ink| {
        UiHdr::with_headroom(h, || {
            let mut actual = DrawList::new();
            let reuse = cache.paint(&mut actual, 1, context, |d| d.fill_rect(SCREEN, ink));
            let expected = DrawList::record(|d| d.fill_rect(SCREEN, ink));
            assert_eq!(actual.first_difference(&expected), None);
            reuse
        })
    };
    let a = Color::rgba(1.25, 0., 0., 0.5);
    let b = Color::rgba(1.75, 0., 0., 0.5);
    assert_eq!(draw(1., &context, Color::WHITE), Reuse::Painted);
    assert_eq!(draw(3., &context, a), Reuse::Painted);
    if std::env::var("HORIZON_UI_REUSE_CHECK").as_deref() != Ok("1") {
        assert_eq!(draw(3., &context, a), Reuse::Reused);
    }
    assert_eq!(draw(3., &context.clone().with_color(a), a), Reuse::Painted);
    assert_eq!(draw(3., &context.clone().with_color(b), b), Reuse::Painted);
    assert_eq!(draw(1., &context, Color::WHITE), Reuse::Painted);
}

#[test]
fn leaving_dialog_releases_its_body_and_reports_closed_once() {
    use horizon_ui::{
        Action,
        controls::Button,
        dialogs::{Dialog, DialogChoice},
    };
    let mut ui = Ui::new();
    let before = ui.add(Button::new("before"));
    ui.set_focus(Some(before));
    let id = ui.add(Dialog::popup("Pick", "", vec![DialogChoice::new("OK")]));
    ui.set_modal(id, true);
    let child = ui.add_child(id, Button::new("inside"));
    let input = InputState::default();
    ui.update(&input, SCREEN, 0.04);
    ui.set_focus(Some(child));
    assert_eq!(ui.focused(), Some(child));
    let point = ui.bounds(child).unwrap().center();
    let dialog = ui.get_mut::<Dialog>(id).unwrap();
    dialog.place_at(Vec2::splat(50.), 16.);
    assert!(dialog.is_animating());
    dialog.close();
    assert!(dialog.is_closing());
    assert_ne!(ui.hit_test(point), Some(child));
    assert!(!ui.focusable_order().contains(&child));
    ui.update(&input, SCREEN, 0.01);
    assert_eq!(ui.focused(), Some(before));
    for _ in 0..140 {
        ui.update(&input, SCREEN, 0.016);
    }
    assert!(!ui.get::<Dialog>(id).unwrap().is_closing());
    assert_eq!(
        ui.drain_actions()
            .filter(|(who, a)| *who == id && matches!(a,Action::Custom(s) if s=="dialog.closed"))
            .count(),
        1
    );
}

#[test]
fn same_advance_label_edit_repaints_exactly_once() {
    use horizon_ui::controls::Label;
    let mut c = UiCompositor::new();
    let module = c.create_module();
    let ui = &mut c.module_mut(module).unwrap().ui;
    ui.font = Font::mono();
    let label = ui.add(Label::new("111"));
    c.update(&InputState::default(), SCREEN, 0.016);
    let capture = |c: &mut UiCompositor| {
        let frame = c.draw_retained();
        (
            frame.repainted,
            frame.layers[0].quad_geometry().collect::<Vec<_>>(),
        )
    };
    let (_, before) = capture(&mut c);
    assert_eq!(capture(&mut c).0, 0);
    c.module_mut(module)
        .unwrap()
        .ui
        .get_mut::<Label>(label)
        .unwrap()
        .set_text("222");
    let (changed, after) = capture(&mut c);
    assert_eq!(changed, 1);
    assert_ne!(before, after);
    assert_eq!(capture(&mut c), (0, after));
}

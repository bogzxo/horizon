//! Portable counterparts to AppleUiCheck, AppleTabsAndTitleBarTests and UICompositor.Focus.
use glam::{Vec2, vec2};
use horizon_core::{Color, Rect};
use horizon_graphics::{Font, Image};
use horizon_input::{Event, InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_ui::{
    Appearance, EventCtx, Intro, Paint, Widget,
    choices::{TabItem, TabStrip},
    compositor::UiCompositor,
    controls::Button,
    dialogs::Dialog,
    panels::{Panel, ProxyEvent, TabEvent, TabPanel, TitleBar},
};

const SCREEN: Rect = Rect::new(0., 0., 800., 600.);
const BAR: Rect = Rect::new(0., 0., 800., 40.);
fn pointer(widget: &mut impl Widget, phase: Phase, at: Vec2) {
    let mut ctx = EventCtx::new(BAR, BAR, true, false, false, true, Font::mono());
    widget.event(
        &mut ctx,
        &Event {
            time: 0.,
            mouse: at,
            modifiers: Default::default(),
            event: InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
        },
    );
}

#[test]
fn document_proxy_distinguishes_menu_drag_drop_and_cancellation() {
    let font = Font::mono();
    let mut bar = TitleBar::new("Notes.txt");
    bar.proxy_path = "/notes/Notes.txt".into();
    bar.document_modified = true;
    let proxy = bar.proxy_bounds(&font, BAR);
    assert!(proxy.width > 0. && proxy.right() <= bar.title_painted_bounds(&font, BAR).x);
    let p = proxy.center();
    let out = p + vec2(0., 120.);
    pointer(&mut bar, Phase::Down, p);
    pointer(&mut bar, Phase::Up, p);
    assert_eq!(bar.take_proxy_events(), [ProxyEvent::Menu(p)]);
    pointer(&mut bar, Phase::Down, p);
    pointer(&mut bar, Phase::Move, out);
    pointer(&mut bar, Phase::Up, out);
    assert_eq!(
        bar.take_proxy_events(),
        [
            ProxyEvent::Drag(bar.proxy_path.clone(), out),
            ProxyEvent::Drop(bar.proxy_path.clone(), out)
        ]
    );
    pointer(&mut bar, Phase::Down, p);
    pointer(&mut bar, Phase::Cancel, out);
    assert_eq!(bar.take_proxy_events(), [ProxyEvent::Cancel]);
}
#[test]
fn horizontal_reorder_vertical_tear_off_and_persistence() {
    let mut tabs = TabStrip::new(
        ["Alpha.cs", "Beta.cs", "Gamma.cs"]
            .map(|s| TabItem::new(s.to_string(), s))
            .to_vec(),
    );
    let initial = tabs.save_state();
    let font = Font::mono();
    let a = tabs.tab_bounds(&font, BAR, 0).center();
    let b = tabs.tab_bounds(&font, BAR, 1).center() + vec2(20., 0.);
    pointer(&mut tabs, Phase::Down, a);
    pointer(&mut tabs, Phase::Move, b);
    pointer(&mut tabs, Phase::Cancel, b);
    assert_eq!(tabs.save_state(), initial);
    assert!(tabs.take_tab_events().contains(&TabEvent::Cancel));
    pointer(&mut tabs, Phase::Down, a);
    pointer(&mut tabs, Phase::Move, b);
    pointer(&mut tabs, Phase::Up, b);
    assert_eq!(tabs.tabs()[0].id, "Beta.cs");
    assert_eq!(tabs.active(), Some(1));
    assert!(
        tabs.take_tab_events()
            .contains(&TabEvent::Moved { from: 0, to: 1 })
    );
    let p = tabs.tab_bounds(&font, BAR, 0).center();
    let out = p + vec2(20., 80.);
    pointer(&mut tabs, Phase::Down, p);
    pointer(&mut tabs, Phase::Move, out);
    pointer(&mut tabs, Phase::Up, out);
    assert_eq!(
        tabs.take_tab_events(),
        [TabEvent::TearOff {
            index: 0,
            position: out
        }]
    );
    assert!(tabs.restore_state(&initial));
    assert_eq!(tabs.save_state(), initial);
    let mut bad = initial.clone();
    bad.order[1] = bad.order[0].clone();
    assert!(!tabs.restore_state(&bad));
    assert_eq!(tabs.save_state(), initial);
    let mut panel = TabPanel::new().with_tabs(["A", "B", "C"]);
    assert!(panel.restore_page_order(&[2, 0, 1], 0));
    assert_eq!(panel.selected(), 1);
    assert!(!panel.restore_page_order(&[1, 1, 2], 0));
    assert_eq!(panel.page_order(), [2, 0, 1]);
}
/// The middle of the dragged tab used to count. A tab that was wider than its neighbour, or as wide, then stayed a
/// place further on when it was brought back to where it was taken.
#[test]
fn a_tab_brought_back_to_where_it_was_taken_is_in_its_old_place() {
    let font = Font::mono();
    for names in [
        ["a_name_that_is_long.cs", "b.cs", "c.cs"],
        ["b.cs", "a_name_that_is_long.cs", "c.cs"],
        ["one.cs", "two.cs", "six.cs"],
    ] {
        let mut tabs = TabStrip::new(names.map(|s| TabItem::new(s.to_string(), s)).to_vec());
        let order = |tabs: &TabStrip| tabs.tabs().iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        for (taken, past) in [(0, 1), (0, 2), (2, 1), (2, 0)] {
            let from = tabs.tab_bounds(&font, BAR, taken).center();
            let own = tabs.tab_bounds(&font, BAR, taken).width;
            let over = tabs.tab_bounds(&font, BAR, past);
            // As far as its leading edge needs to be a little past the middle of the other tab.
            let there = if past > taken {
                over.center().x + 3.0 - own * 0.5
            } else {
                over.center().x - 3.0 + own * 0.5
            };
            pointer(&mut tabs, Phase::Down, from);
            pointer(&mut tabs, Phase::Move, vec2(there, from.y));
            assert_eq!(order(&tabs)[past], names[taken], "{names:?}, {taken} past {past}");
            pointer(&mut tabs, Phase::Move, from);
            pointer(&mut tabs, Phase::Up, from);
            assert_eq!(order(&tabs), names, "{taken} past {past} and back");
            tabs.take_tab_events();
        }
    }
}
#[test]
fn focus_moves_between_modules_in_both_directions() {
    let mut c = UiCompositor::new();
    let a = c.create_module();
    let b = c.create_module();
    let first = c.module_mut(a).unwrap().ui.add(Button::new("One"));
    let second = c.module_mut(b).unwrap().ui.add(Button::new("Two"));
    c.update(&InputState::default(), SCREEN, 0.016);
    c.module_mut(a).unwrap().ui.set_focus(Some(first));
    assert_eq!(c.focus_next(), Some((b, second)));
    assert_eq!(c.module(a).unwrap().ui.focused(), None);
    assert_eq!(c.focus_previous(), Some((a, first)));
}
struct Artwork(Image);
impl Widget for Artwork {
    fn measure(&self, _: &Font, _: Vec2) -> Vec2 {
        vec2(100., 100.)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        let p = ctx.bounds.min();
        ctx.canvas.image(&self.0, ctx.bounds, Color::WHITE);
        ctx.canvas
            .fill_triangle(p, p + vec2(20., 0.), p + vec2(0., 20.), Color::WHITE);
        ctx.canvas.text(ctx.font, "Notes", p, 14., Color::WHITE);
    }
}
#[test]
fn retained_image_mesh_and_text_interpolate_once_until_motion_is_reduced() {
    let mut c = UiCompositor::new();
    let id = c.create_module();
    let ui = &mut c.module_mut(id).unwrap().ui;
    let parent = ui.add(Panel::new());
    ui.style_mut(parent).unwrap().size = vec2(180., 140.);
    ui.visual_mut(parent).unwrap().opacity = 0.5;
    let child = ui.add_child(parent, Artwork(Image::solid(Color::WHITE)));
    let v = ui.visual_mut(child).unwrap();
    v.intro = Intro::Fade;
    v.intro_time = 0.5;
    ui.play_intro(child, 0.);
    c.update(&InputState::default(), SCREEN, 0.05);
    let frame = c.draw_retained_between(0.4);
    assert_eq!(frame.repainted, 1);
    assert!(frame.layers[0].mesh_vertex_count() >= 3);
    assert_eq!(c.draw_retained_between(0.4).repainted, 0);
    assert_eq!(c.draw_retained_between(0.8).repainted, 1);
    let ui = &mut c.module_mut(id).unwrap().ui;
    ui.set_appearance(Appearance {
        reduce_motion: true,
        ..Default::default()
    });
    c.update(&InputState::default(), SCREEN, 0.016);
    assert_eq!(c.module(id).unwrap().ui.visual(child).unwrap().opacity, 1.);
    assert_eq!(c.draw_retained_between(0.2).repainted, 1);
    assert_eq!(c.draw_retained_between(0.9).repainted, 0);
    let mut sheet = Dialog::sheet("Save?", "Notes", vec![]).with_top_bar_height(40.);
    let mut ctx = EventCtx::new(SCREEN, SCREEN, true, false, false, true, Font::mono());
    sheet.shake();
    sheet.tick(&mut ctx, 0.016);
    assert_eq!(sheet.shake_offset_x(), 0.);
    assert_eq!(sheet.card_rect(&ctx.font, SCREEN).y, 40.);
    c.module_mut(id)
        .unwrap()
        .ui
        .set_appearance(Appearance::default());
}

#[test]
fn spring_retarget_preserves_velocity_and_drawer_reverses() {
    use horizon_tween::{UICorners, UISpring, UISpring2D};
    let mut spring = UISpring::new(0.);
    spring.set_target(1.);
    for _ in 0..6 {
        spring.step(1. / 60., 0.22, 0.85);
    }
    let before = (spring.value(), spring.velocity());
    spring.set_target(0.);
    assert_eq!(before, (spring.value(), spring.velocity()));
    let mut xy = UISpring2D::new(Vec2::ZERO);
    xy.set_target(vec2(100., -50.));
    let mut ui = horizon_ui::Ui::new();
    let panel = ui.add(Panel::new());
    ui.visual_mut(panel).unwrap().slide = horizon_ui::SlideDirection::Left;
    ui.show(panel, false, false);
    ui.update(&InputState::default(), SCREEN, 0.016);
    assert!(!ui.is_wanted(panel));
    ui.show(panel, true, false);
    for _ in 0..240 {
        spring.step(1. / 60., 0.22, 0.85);
        xy.step(1. / 60., 0.22, 0.85);
        ui.update(&InputState::default(), SCREEN, 1. / 60.);
    }
    assert!(ui.is_visible(panel) && !ui.visual(panel).unwrap().sliding());
    assert!(spring.is_settled() && xy.is_settled());
    assert_eq!(UICorners::concentric(16., 4.), 12.);
}
#[test]
fn centered_accessory_reserves_space_and_hiding_it_restores_title() {
    let mut ui = horizon_ui::Ui::new();
    let mut bar = TitleBar::new("PlayerController.cs");
    bar.proxy_path = "/workspace/src/PlayerController.cs".into();
    let id = ui.add(bar);
    ui.style_mut(id).unwrap().size = BAR.size();
    let pill = ui.add_child(id, Button::new("Run"));
    ui.style_mut(pill).unwrap().size = vec2(100., 28.);
    ui.get_mut::<TitleBar>(id).unwrap().center_accessory = Some(pill);
    ui.update(&InputState::default(), SCREEN, 0.016);
    let bounds = ui.bounds(id).unwrap();
    let pill_bounds = ui.bounds(pill).unwrap();
    let bar = ui.get::<TitleBar>(id).unwrap();
    assert!((pill_bounds.center().x - bounds.center().x).abs() < 0.5);
    assert!(bar.proxy_bounds(&ui.font, bounds).width > 0.);
    assert!(bar.title_painted_bounds(&ui.font, bounds).right() <= pill_bounds.x);
    ui.set_visible(pill, false);
    ui.update(&InputState::default(), SCREEN, 0.016);
    let title = ui
        .get::<TitleBar>(id)
        .unwrap()
        .title_painted_bounds(&ui.font, bounds);
    assert!(title.width > 20. && title.right() > pill_bounds.x);
}
#[test]
fn closing_modal_module_hands_focus_back_to_live_owner() {
    let mut c = UiCompositor::new();
    let a = c.create_module();
    let ui = &mut c.module_mut(a).unwrap().ui;
    let first = ui.add(Button::new("Edit"));
    ui.set_focus(Some(first));
    let sheet = c.create_module();
    let ui = &mut c.module_mut(sheet).unwrap().ui;
    let dlg = ui.add(Dialog::info("Unsaved", "Save?"));
    ui.set_modal(dlg, true);
    c.update(&InputState::default(), SCREEN, 0.016);
    assert_eq!(c.module(a).unwrap().ui.focused(), None);
    c.module_mut(sheet).unwrap().enabled = false;
    c.update(&InputState::default(), SCREEN, 0.016);
    assert_eq!(c.module(a).unwrap().ui.focused(), Some(first));
}

// Horizon.Testing/Checks/UIPartsCheck.cs manually resizes an object with no automatic grips.
#[test]
fn manual_resize_snaps_from_initial_bounds_and_ends_once() {
    use horizon_ui::{Action, RESIZE_ENDED, RESIZED, ResizeEdges as Edge, Ui};
    let mut ui = Ui::new();
    let id = ui.add(Panel::new());
    let other = ui.add(Panel::new());
    let style = ui.style_mut(id).unwrap();
    style.size = vec2(240., 220.);
    style.min = vec2(200., 20.);
    style.max = vec2(420., 300.);
    ui.update(&InputState::default(), SCREEN, 0.);
    let b = ui.bounds(id).unwrap();
    assert_eq!(
        ui.edges_at(id, vec2(b.right() + 3., b.y - 3.), Edge::ALL, 6., 4.),
        Edge::RIGHT | Edge::TOP
    );
    assert_eq!(
        ui.edges_at(id, vec2(b.right() + 3., b.y - 30.), Edge::ALL, 6., 4.),
        Edge::NONE
    );
    assert!(ui.begin_resize(id, Edge::RIGHT, vec2(100., 0.)));
    assert!(ui.is_resizing(id));
    assert_eq!(ui.captured(), Some(id));
    assert_eq!(ui.visual(id).unwrap().active_grip(), Edge::RIGHT);
    assert!(!ui.begin_resize(other, Edge::LEFT, Vec2::ZERO));
    assert!(!ui.end_resize(other));
    assert!(ui.drag_resize(id, vec2(113., 0.), 8.));
    assert_eq!(ui.style(id).unwrap().size, vec2(256., 220.));
    assert!(!ui.drag_resize(id, vec2(113., 0.), 8.));
    assert!(ui.drag_resize(id, vec2(500., 0.), 8.));
    assert_eq!(ui.style(id).unwrap().size.x, 420.);
    assert!(ui.drag_resize(id, vec2(104., 0.), 8.)); // 244 / 8 is the even tie at 240
    assert_eq!(ui.style(id).unwrap().size.x, 240.);
    assert!(ui.end_resize(id));
    assert!(!ui.end_resize(id));
    assert_eq!(ui.captured(), None);
    assert_eq!(ui.visual(id).unwrap().active_grip(), Edge::NONE);
    let events: Vec<_> = ui
        .drain_actions()
        .filter_map(|(target, action)| match action {
            Action::Custom(name) if target == id => Some(name),
            _ => None,
        })
        .collect();
    assert_eq!(events, [RESIZED, RESIZED, RESIZED, RESIZE_ENDED]);
}
#[test]
fn anchored_drag_keeps_opposite_corner_and_escape_commits_latest_size() {
    use horizon_ui::{Action, RESIZE_ENDED, ResizeEdges as Edge, Ui};
    let mut ui = Ui::new();
    let id = ui.add(Panel::new());
    ui.style_mut(id).unwrap().size = vec2(240., 120.);
    ui.style_mut(id).unwrap().pivot = Some(horizon_core::Origin::Center);
    ui.update(&InputState::default(), SCREEN, 0.);
    assert!(ui.begin_resize(id, Edge::LEFT | Edge::TOP, vec2(100., 100.)));
    assert!(ui.drag_resize_anchored(id, vec2(60., 96.), 0., true, false));
    let style = ui.style(id).unwrap();
    assert_eq!(style.size, vec2(280., 140.));
    assert_eq!(style.position, vec2(-20., -10.));
    assert!(ui.drag_resize_anchored(id, vec2(90., 96.), 0., false, true));
    assert_eq!(ui.style(id).unwrap().position, Vec2::ZERO);
    let mut input = InputState::default();
    input.push(InputEvent::key(horizon_input::Key::Escape, true));
    ui.update(&input, SCREEN, 0.016);
    assert_eq!(ui.style(id).unwrap().size, vec2(260., 128.));
    assert!(!ui.is_resizing(id));
    assert!(!ui.end_resize(id));
    assert_eq!(
        ui.drain_actions()
            .filter(|(_, a)| matches!(a,Action::Custom(s) if s==RESIZE_ENDED))
            .count(),
        1
    );
}

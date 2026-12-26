use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, InputState, Modifiers, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::panels::ScrollPanel;
use horizon_ui::{Action, EventCtx, Paint, Theme, Ui, Widget};

#[derive(Default)]
struct HitProbe {
    hits: std::cell::Cell<u32>,
}

impl Widget for HitProbe {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(100.0, 40.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, ctx.theme.surface);
    }
    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if let InputEvent::Pointer(p) = &event.event {
            if p.phase == Phase::Down && p.button == MouseButton::Left {
                self.hits.set(self.hits.get() + 1);
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
        }
    }
}

#[derive(Default)]
struct BackdropBlocker;

impl Widget for BackdropBlocker {
    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        Vec2::new(100.0, 40.0)
    }
    fn paint(&self, ctx: &mut Paint<'_>) {
        ctx.canvas.fill_rect(ctx.bounds, Color::WHITE);
    }
    fn hit_test_visible(&self) -> bool {
        true
    }
}

// C# HorizonUIUpstreamFixesTests.IsHitTestVisible_false_lets_filled_panel_pass_hits_through_to_underneath
// Rust mapping: runtime hit-test visibility override lets an overlaying node pass hits through.
#[test]
fn hit_test_visible_false_passes_pointer_through_to_underneath() {
    let mut ui = Ui::new();
    ui.theme = Theme::dark();
    let under = ui.add(HitProbe::default());
    let over = ui.add(BackdropBlocker);
    ui.set_style(
        under,
        Style {
            size: Vec2::new(200.0, 80.0),
            ..Style::default()
        },
    );
    ui.set_style(
        over,
        Style {
            size: Vec2::new(200.0, 80.0),
            ..Style::default()
        },
    );

    let mut input = InputState::default();
    input.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(400.0, 300.0),
        MouseButton::Left,
    )));
    ui.update(&input, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
    let actions: Vec<_> = ui.drain_actions().collect();
    assert!(
        actions.is_empty(),
        "top hit-test-visible blocker should intercept: {actions:?}"
    );

    let center = Vec2::new(400.0, 300.0);
    assert_eq!(ui.hit_test(center), Some(over));
    ui.set_hit_test_visible(over, false);
    assert_eq!(ui.hit_test(center), Some(under));
    let mut input2 = InputState::default();
    input2.push(InputEvent::Pointer(Pointer::mouse(
        Phase::Down,
        Vec2::new(400.0, 300.0),
        MouseButton::Left,
    )));
    ui.update(&input2, Rect::new(0.0, 0.0, 800.0, 600.0), 0.0);
    let actions: Vec<_> = ui.drain_actions().collect();
    assert_eq!(actions, vec![(under, Action::Pressed)]);
}

// C# HorizonUIUpstreamFixesTests.ScrollPanel_retains_Offset_and_ScrollToTop_requested_before_first_layout
// Rust mapping: set_offset before viewport/content known is retained/clamped when layout info arrives.
#[test]
fn scroll_panel_retains_offset_requested_before_first_layout() {
    let mut scroll = ScrollPanel::new();
    scroll.set_offset(150.0);
    scroll.set_viewport_height(100.0);
    scroll.set_content_height(400.0);
    assert_eq!(scroll.offset(), 150.0);
}

#[test]
fn scroll_panel_scroll_to_top_before_viewport_is_applied_after_layout() {
    let mut scroll = ScrollPanel::new();
    scroll.set_offset(150.0);
    scroll.set_viewport_height(100.0);
    scroll.set_content_height(400.0);
    assert_eq!(scroll.offset(), 150.0);

    scroll.scroll_to_top(false);
    scroll.set_viewport_height(100.0);
    scroll.set_content_height(400.0);
    assert_eq!(scroll.offset(), 0.0);
}

// C# ScrollToTop(target) aligns the top. Minimal reveal is covered in panel_contracts.
#[test]
fn scroll_panel_scroll_into_view_requested_before_first_layout_is_applied() {
    let mut scroll = ScrollPanel::new();
    // target top at 160 in content coords, row height 40 (like C# 4th item * 40)
    scroll.scroll_target_to_top(160.0, false);
    assert!(scroll.has_pending_scroll());
    scroll.set_viewport_height(100.0);
    scroll.set_content_height(400.0);
    assert_eq!(scroll.offset(), 160.0);
}

#[test]
fn scroll_panel_scroll_to_end_before_layout_reaches_end_when_measured() {
    let mut scroll = ScrollPanel::new();
    scroll.scroll_to_end();
    scroll.set_viewport_height(100.0);
    scroll.set_content_height(400.0);
    assert_eq!(scroll.offset(), 300.0);
}

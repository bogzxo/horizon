use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton};
use horizon_ui::dialogs::{Dialog, DialogChoice, DialogOutcome};
use horizon_ui::theme::Theme;
use horizon_ui::{EventCtx, Paint, Widget};

fn test_font() -> Font {
    Font::inter()
}

fn make_ctx(bounds: Rect, viewport: Rect, focused: bool) -> EventCtx {
    EventCtx::new(bounds, viewport, focused, true, false, true, test_font())
}

fn ev(input: InputEvent) -> Event {
    Event {
        time: 0.0,
        event: input,
        modifiers: Modifiers::default(),
        mouse: Vec2::ZERO,
    }
}

fn paint_dialog(dialog: &Dialog, font: &Font, vp: Rect) {
    let mut canvas = Canvas::new();
    let theme = Theme::dark();
    let mut pctx = Paint {
        canvas: &mut canvas,
        font,
        theme: &theme,
        bounds: vp,
        viewport: vp,
        scale: 1.0,
        focused: true,
        hovered: false,
        pressed: false,
        enabled: true,
    };
    dialog.paint(&mut pctx);
}

#[test]
fn validate_rejects_button_enter_escape_and_cancel_without_closing() {
    let vp = Rect::new(0.0, 0.0, 640.0, 360.0);
    let font = test_font();
    let mut dlg = Dialog::new(
        "Confirm",
        "Need valid input",
        vec![DialogChoice::new("OK"), DialogChoice::new("Cancel")],
    )
    .with_choice_validator(0, || false)
    .with_choice_validator(1, || false);

    // Button click on primary (OK) is rejected.
    paint_dialog(&dlg, &font, vp);
    let ok_rect = dlg.button_rects(&font, vp)[0];
    let center = ok_rect.center();
    let mut ctx = make_ctx(vp, vp, true);
    dlg.event(
        &mut ctx,
        &ev(InputEvent::mouse(MouseButton::Left, true, center)),
    );
    dlg.event(
        &mut ctx,
        &ev(InputEvent::mouse(MouseButton::Left, false, center)),
    );
    assert!(dlg.is_open(), "rejected click must not close");
    assert_eq!(dlg.outcome(), None);

    // Default Enter activates focused button (OK) and is rejected.
    let mut ctx = make_ctx(vp, vp, true);
    dlg.event(&mut ctx, &ev(InputEvent::key(Key::Enter, true)));
    assert!(dlg.is_open(), "rejected Enter must not close");
    assert_eq!(dlg.outcome(), None);

    // Escape routes to last choice (Cancel) and is also rejected by validator.
    let mut ctx = make_ctx(vp, vp, true);
    dlg.event(&mut ctx, &ev(InputEvent::key(Key::Escape, true)));
    assert!(dlg.is_open(), "rejected Escape/cancel must not close");
    assert_eq!(dlg.outcome(), None);
}

#[test]
fn validate_accepts_then_closes_once() {
    let vp = Rect::new(0.0, 0.0, 640.0, 360.0);
    let mut dlg = Dialog::new(
        "Confirm",
        "Ready",
        vec![DialogChoice::new("OK"), DialogChoice::new("Cancel")],
    )
    .with_choice_validator(0, || true);

    let mut ctx = make_ctx(vp, vp, true);
    dlg.event(&mut ctx, &ev(InputEvent::key(Key::Enter, true)));
    assert!(!dlg.is_open());
    assert_eq!(
        dlg.outcome(),
        Some(&DialogOutcome::Choice {
            index: 0,
            label: "OK".to_string()
        })
    );

    // Second activation after close is a no-op (no double close/outcome change).
    let mut ctx2 = make_ctx(vp, vp, true);
    dlg.event(&mut ctx2, &ev(InputEvent::key(Key::Enter, true)));
    assert_eq!(
        dlg.outcome(),
        Some(&DialogOutcome::Choice {
            index: 0,
            label: "OK".to_string()
        })
    );
}

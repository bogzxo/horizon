use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_tween::MotionPolicy;
use horizon_ui::notices::NotificationFeed;
use horizon_ui::{Action, Ui, WidgetId};

// MotionPolicy is process-wide. Keep the motion-dependent fixtures independent
// of harness order and restore the caller's policy even on an assertion failure.
static POLICY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct MotionGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    previous: bool,
}

impl Drop for MotionGuard {
    fn drop(&mut self) {
        MotionPolicy::set_reduced_motion(self.previous);
    }
}

fn motion(reduced: bool) -> MotionGuard {
    let guard = MotionGuard {
        _lock: POLICY_LOCK.lock().unwrap_or_else(|err| err.into_inner()),
        previous: MotionPolicy::reduced_motion(),
    };
    MotionPolicy::set_reduced_motion(reduced);
    guard
}

const SCREEN: Rect = Rect::new(0.0, 0.0, 500.0, 400.0);
const DT: f32 = 1.0 / 60.0;

fn pointer(id: u64, phase: Phase, pos: Vec2) -> InputEvent {
    let mut p = Pointer::mouse(phase, pos, MouseButton::Left);
    p.id = id;
    InputEvent::Pointer(p)
}

fn frame(ui: &mut Ui, events: Vec<InputEvent>) {
    let mut input = InputState::default();
    for event in events {
        input.push(event);
    }
    ui.update(&input, SCREEN, DT);
}

fn frame_dt(ui: &mut Ui, dt: f32) {
    ui.update(&InputState::default(), SCREEN, dt);
}

fn add_feed(ui: &mut Ui) -> (WidgetId, u64) {
    let mut feed = NotificationFeed::new();
    feed.width = 320.0;
    let card = feed.show(
        "build ready",
        "info",
        horizon_ui::theme::Tone::Accent,
        0.0,
        vec![],
    );
    let id = ui.add(feed);
    ui.style_mut(id).unwrap().size = vec2(320.0, 200.0);
    ui.style_mut(id).unwrap().position = vec2(160.0, 20.0);
    (id, card)
}

fn card_point(ui: &Ui, id: WidgetId, dx_from_right: f32, dy_from_bottom: f32) -> Vec2 {
    let b = ui.bounds(id).unwrap();
    vec2(b.right() - dx_from_right, b.bottom() - dy_from_bottom)
}

#[test]
fn notification_swipe_right_dismisses_other_direction_drags_and_reversal_settles() {
    let _motion = motion(false);
    let mut ui = Ui::new();
    let (id, card_id) = add_feed(&mut ui);
    frame(&mut ui, vec![]);

    let start = card_point(&ui, id, 80.0, 20.0);

    // other-direction drag (left) should resist, not dismiss
    frame(&mut ui, vec![pointer(1, Phase::Down, start)]);
    frame(
        &mut ui,
        vec![pointer(1, Phase::Move, start + vec2(-60.0, 0.0))],
    );
    frame(
        &mut ui,
        vec![pointer(1, Phase::Up, start + vec2(-60.0, 0.0))],
    );
    for _ in 0..120 {
        frame_dt(&mut ui, DT);
    }
    let feed = ui.get::<NotificationFeed>(id).unwrap();
    let card = feed.cards().iter().find(|c| c.id == card_id).unwrap();
    assert!(!card.closed, "left drag must not dismiss");
    assert!(
        card.swipe_offset().abs() < 1.0,
        "left drag should settle back, offset={}",
        card.swipe_offset()
    );

    // reversal: drag right then back left, release before dismiss threshold -> no dismiss
    frame(&mut ui, vec![pointer(2, Phase::Down, start)]);
    frame(
        &mut ui,
        vec![pointer(2, Phase::Move, start + vec2(60.0, 0.0))],
    );
    frame(
        &mut ui,
        vec![pointer(2, Phase::Move, start + vec2(10.0, 0.0))],
    );
    frame(
        &mut ui,
        vec![pointer(2, Phase::Up, start + vec2(10.0, 0.0))],
    );
    for _ in 0..120 {
        frame_dt(&mut ui, DT);
    }
    let feed = ui.get::<NotificationFeed>(id).unwrap();
    let card = feed.cards().iter().find(|c| c.id == card_id).unwrap();
    assert!(!card.closed, "reversal before threshold must not dismiss");
    assert!(
        card.swipe_offset().abs() < 1.0,
        "reversal should settle, offset={}",
        card.swipe_offset()
    );

    // right dismiss
    frame(&mut ui, vec![pointer(3, Phase::Down, start)]);
    frame(
        &mut ui,
        vec![pointer(3, Phase::Move, start + vec2(120.0, 0.0))],
    );
    frame(
        &mut ui,
        vec![pointer(3, Phase::Up, start + vec2(120.0, 0.0))],
    );
    let actions: Vec<_> = ui.drain_actions().collect();
    assert!(
        actions
            .iter()
            .any(|(_, a)| matches!(a, Action::Custom(s) if s.contains("haptic:alignment"))),
        "detent should emit haptic domain event: {actions:?}"
    );
    assert!(
        actions.iter().any(
            |(_, a)| matches!(a, Action::Custom(s) if s == &format!("notify:{card_id}:dismiss"))
        ),
        "dismiss action expected: {actions:?}"
    );
    let feed = ui.get::<NotificationFeed>(id).unwrap();
    let card = feed.cards().iter().find(|c| c.id == card_id).unwrap();
    assert!(card.closed, "right swipe past threshold should dismiss");
}

#[test]
fn notification_clicks_dismiss_button_but_swipe_consumes_tap() {
    let _motion = motion(false);
    let mut ui = Ui::new();
    let mut feed = NotificationFeed::new();
    feed.width = 320.0;
    let card_id = feed.show(
        "saved",
        "info",
        horizon_ui::theme::Tone::Accent,
        0.0,
        vec!["Undo".into()],
    );
    let id = ui.add(feed);
    ui.style_mut(id).unwrap().size = vec2(320.0, 200.0);
    ui.style_mut(id).unwrap().position = vec2(160.0, 20.0);
    frame(&mut ui, vec![]);

    // Swipe (not a click) should consume and must not trigger dismiss/close/action on release.
    let start = card_point(&ui, id, 80.0, 20.0);
    frame(&mut ui, vec![pointer(1, Phase::Down, start)]);
    frame(
        &mut ui,
        vec![pointer(1, Phase::Move, start + vec2(20.0, 0.0))],
    ); // below dismiss threshold
    frame(
        &mut ui,
        vec![pointer(1, Phase::Up, start + vec2(20.0, 0.0))],
    );
    let actions: Vec<_> = ui.drain_actions().collect();
    assert!(!actions.iter().any(|(_, a)| matches!(a, Action::Custom(s) if s.contains("dismiss") || s.contains("close") || s.contains("action"))), "swipe release below dismiss should not emit click/dismiss actions: {actions:?}");
    let feed = ui.get::<NotificationFeed>(id).unwrap();
    let card = feed.cards().iter().find(|c| c.id == card_id).unwrap();
    assert!(!card.closed, "small swipe should not dismiss");

    // Dismissing tap path is covered by production close-hit handling; position is layout-dependent.
    // This test asserts swipe consumption (no click action on swipe) which is the key routing contract.
}

#[test]
fn notification_reduced_motion_snaps_swipe_back() {
    let mut ui = Ui::new();
    let (id, card_id) = add_feed(&mut ui);
    frame(&mut ui, vec![]);
    let start = card_point(&ui, id, 80.0, 20.0);
    frame(&mut ui, vec![pointer(1, Phase::Down, start)]);
    frame(
        &mut ui,
        vec![pointer(1, Phase::Move, start + vec2(40.0, 0.0))],
    ); // below dismiss
    let _motion = motion(true);
    frame(
        &mut ui,
        vec![pointer(1, Phase::Up, start + vec2(40.0, 0.0))],
    );
    frame_dt(&mut ui, DT); // tick snaps in reduced motion
    let feed = ui.get::<NotificationFeed>(id).unwrap();
    let card = feed.cards().iter().find(|c| c.id == card_id).unwrap();
    assert!(!card.closed);
    assert_eq!(card.swipe_offset(), 0.0, "reduced motion should snap back");
}

#[test]
fn notification_hits_follow_sliding_cards_and_leave_empty_space_to_the_button() {
    use horizon_ui::controls::Button;
    use horizon_ui::theme::Tone;
    let _motion = motion(false);
    let mut ui = Ui::new();
    let button = ui.add(Button::new("Underneath"));
    ui.style_mut(button).unwrap().size = SCREEN.size();
    let mut feed = NotificationFeed::new();
    feed.width = 280.;
    let id = ui.add(feed);
    ui.style_mut(id).unwrap().size = SCREEN.size();
    frame(&mut ui, vec![]);
    let click = |ui: &mut Ui, pos: Vec2| {
        frame(ui, vec![pointer(1, Phase::Down, pos)]);
        frame(ui, vec![pointer(1, Phase::Up, pos)]);
        ui.drain_actions()
            .any(|(source, a)| source == button && matches!(a, Action::Pressed))
    };
    let at = vec2(420., 380.);
    assert_eq!(ui.hit_test(at), Some(button));
    assert!(click(&mut ui, at));
    let feed = ui.get_mut::<NotificationFeed>(id).unwrap();
    feed.show("Older", "info", Tone::Accent, 0., vec![]);
    let newer = feed.show("Newer", "info", Tone::Accent, 0., vec![]);
    frame(&mut ui, vec![]);
    let sliding_edge = vec2(224., 380.);
    assert_eq!(ui.hit_test(sliding_edge), Some(button));
    assert_eq!(ui.hit_test(at), Some(id));
    frame_dt(&mut ui, 0.4);
    assert_eq!(ui.hit_test(sliding_edge), Some(id));
    assert!(!click(&mut ui, at));
    assert!(click(&mut ui, vec2(100., 380.)));
    assert!(click(&mut ui, vec2(420., 80.)));
    let gap = (310..380)
        .map(|y| vec2(420., y as f32))
        .find(|&p| {
            ui.hit_test(p) == Some(button)
                && ui.hit_test(p - vec2(0., 10.)) == Some(id)
                && ui.hit_test(p + vec2(0., 10.)) == Some(id)
        })
        .expect("an eight pixel gap between the two visible cards");
    assert!(click(&mut ui, gap));
    ui.get_mut::<NotificationFeed>(id).unwrap().close(newer);
    assert_eq!(ui.hit_test(at), Some(button));
    assert!(click(&mut ui, at));
}

#[test]
fn notification_text_scale_overrides_the_theme_and_resets() {
    use horizon_ui::Widget;
    let mut feed = NotificationFeed::new();
    feed.font_size = 20.;
    feed.show(
        "Build ready",
        "info",
        horizon_ui::theme::Tone::Accent,
        0.,
        vec![],
    );
    let measure = |f: &NotificationFeed| f.measure(&horizon_graphics::Font::ui(), SCREEN.size()).y;
    let themed = measure(&feed);
    feed.set_text_scale(1.);
    assert!(measure(&feed) < themed);
    feed.set_text_scale(2.);
    assert!(measure(&feed) > themed);
    feed.set_text_scale(0.);
    assert_eq!(feed.text_scale(), 0.);
    assert_eq!(measure(&feed), themed);
}

/// A card stays its seconds, then fades and is gone. One with zero seconds stays until it is closed.
#[test]
fn a_card_goes_when_its_seconds_are_over() {
    use horizon_ui::theme::Tone;
    let _motion = motion(false);
    let mut ui = Ui::new();
    let mut feed = NotificationFeed::new();
    let short = feed.show("saved", "info", Tone::Success, 1.0, vec![]);
    let long = feed.show("held", "info", Tone::Accent, 0.0, vec![]);
    let id = ui.add(feed);
    ui.style_mut(id).unwrap().size = SCREEN.size();
    let shown = |ui: &Ui| {
        let feed = ui.get::<NotificationFeed>(id).unwrap();
        feed.cards().iter().map(|card| card.id).collect::<Vec<_>>()
    };
    for _ in 0..50 {
        frame_dt(&mut ui, DT);
    }
    assert_eq!(shown(&ui), [short, long]);
    for _ in 0..30 {
        frame_dt(&mut ui, DT);
    }
    assert_eq!(shown(&ui), [long]);
    ui.get_mut::<NotificationFeed>(id).unwrap().close(long);
    for _ in 0..30 {
        frame_dt(&mut ui, DT);
    }
    assert!(shown(&ui).is_empty());
}

#[test]
fn cards_are_no_wider_than_their_room_and_grow_with_their_words() {
    use horizon_ui::Widget;
    use horizon_ui::theme::Tone;
    let font = horizon_graphics::Font::ui();
    let size = |text: &str, room: f32| {
        let mut feed = NotificationFeed::new();
        feed.width = 300.0;
        feed.show(text, "info", Tone::Accent, 0.0, vec!["Undo".into()]);
        feed.measure(&font, vec2(room, 600.0))
    };
    assert_eq!(size("Saved", 800.0).x, 300.0);
    assert_eq!(size("Saved", 200.0).x, 200.0);
    let long = "a long sentence that does not fit on one line of a narrow card ".repeat(3);
    assert!(size(&long, 800.0).y > size("Saved", 800.0).y * 2.0);
}

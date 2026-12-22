//! AppleTabsAndTitleBarTests through retained UI input and capture.
use glam::{Vec2, vec2};
use horizon_core::Rect;
use horizon_input::{InputEvent, InputState, MouseButton, Phase, Pointer};
use horizon_layout::Style;
use horizon_ui::{
    Action, Ui, WidgetId,
    choices::{TabItem, TabStrip},
    panels::{TabEvent, TabTearEvent as Tear},
};

const SCREEN: Rect = Rect::new(0., 0., 800., 600.);
struct Rig {
    ui: Ui,
    id: WidgetId,
    tab: Vec2,
    bounds: Rect,
    actions: Vec<Action>,
    input: InputState,
}
impl Rig {
    fn new() -> Self {
        let mut ui = Ui::new();
        let mut strip = TabStrip::new(
            ["One.cs", "Two.cs"]
                .map(|s| TabItem::new(s.to_owned(), s))
                .to_vec(),
        );
        strip.set_active(0);
        strip.set_tear_off_tracking(true);
        let id = ui.add(strip);
        ui.set_style(
            id,
            Style {
                size: vec2(500., 32.),
                ..Default::default()
            },
        );
        let input = InputState::default();
        ui.update(&input, SCREEN, 0.016);
        let bounds = ui.bounds(id).unwrap();
        let tab = ui
            .get::<TabStrip<String>>(id)
            .unwrap()
            .tab_bounds(&ui.font, bounds, 1)
            .center();
        Self {
            ui,
            id,
            tab,
            bounds,
            actions: vec![],
            input,
        }
    }
    fn send(&mut self, phase: Phase, at: Vec2) {
        self.input.end_frame();
        self.input.push(InputEvent::Pointer(Pointer::mouse(
            phase,
            at,
            MouseButton::Left,
        )));
        self.ui.update(&self.input, SCREEN, 0.016);
        self.actions.extend(self.ui.drain_actions().map(|(_, a)| a));
    }
    fn strip(&mut self) -> &mut TabStrip<String> {
        self.ui.get_mut(self.id).unwrap()
    }
    fn preview(&mut self) -> Vec<Tear> {
        self.strip().take_tear_off_events()
    }
    fn selections(&self) -> Vec<usize> {
        self.actions
            .iter()
            .filter_map(|a| {
                if let Action::Selected(i) = a {
                    Some(*i)
                } else {
                    None
                }
            })
            .collect()
    }
}

#[test]
fn tab_strip_tear_off_fires_move_cancel_and_drop_across_vertical_threshold() {
    let mut r = Rig::new();
    r.send(Phase::Down, r.tab);
    assert_eq!(r.ui.captured(), Some(r.id));
    let below = vec2(r.tab.x, r.bounds.bottom() + 32.);
    r.send(Phase::Move, below);
    assert_eq!(
        r.preview(),
        [Tear::Move {
            index: 1,
            position: below
        }]
    );
    r.send(Phase::Move, vec2(r.tab.x, r.bounds.bottom() + 10.));
    assert_eq!(r.preview(), [Tear::Cancel]);
    assert_eq!(r.ui.captured(), Some(r.id));
    let above = vec2(r.tab.x + 12., r.bounds.y - 36.);
    r.send(Phase::Move, above);
    assert_eq!(
        r.preview(),
        [Tear::Move {
            index: 1,
            position: above
        }]
    );
    r.send(Phase::Up, above);
    assert_eq!(
        r.preview(),
        [Tear::Drop {
            index: 1,
            position: above
        }]
    );
    assert_eq!(
        r.strip().take_tab_events(),
        [TabEvent::TearOff {
            index: 1,
            position: above
        }]
    );
    assert_eq!(
        r.actions
            .iter()
            .filter(|a| matches!(a,Action::Custom(s) if s=="tab-tear-off:1"))
            .count(),
        1
    );
    assert!(r.selections().is_empty());
    assert_eq!(r.strip().active(), Some(0));
    assert_eq!(r.ui.captured(), None);
}

#[test]
fn strict_entry_inclusive_cancel_and_pointer_cancellation() {
    let mut r = Rig::new();
    let pt = r.tab;
    let edge = r.bounds.y;
    let at = |dist| vec2(pt.x, edge - dist);
    r.send(Phase::Move, at(31.));
    assert_eq!(r.ui.captured(), None);
    r.send(Phase::Down, pt);
    for d in [26., 27., 25., 22., 21., 26., 28.] {
        r.send(Phase::Move, at(d));
    }
    let moved = |d| Tear::Move {
        index: 1,
        position: at(d),
    };
    assert_eq!(
        r.preview(),
        [moved(27.), moved(25.), Tear::Cancel, moved(28.)]
    );
    r.send(Phase::Cancel, at(28.));
    assert_eq!(r.preview(), [Tear::Cancel]);
    assert_eq!(r.ui.captured(), None);
    r.send(Phase::Up, pt);
    assert_eq!(r.strip().take_tab_events(), [TabEvent::Cancel]);
    assert!(r.preview().is_empty());
    assert!(r.selections().is_empty());
    r.send(Phase::Down, pt);
    assert!(r.selections().is_empty());
    r.send(Phase::Up, pt);
    assert_eq!(r.selections(), [1]);
    assert_eq!(r.ui.captured(), None);
}

#[test]
fn opting_out_keeps_only_committed_drop_and_uses_release_coordinates() {
    let mut r = Rig::new();
    r.strip().set_tear_off_tracking(false);
    r.send(Phase::Down, r.tab);
    r.send(Phase::Move, r.tab + vec2(0., 72.));
    r.send(Phase::Up, r.tab);
    assert!(r.preview().is_empty());
    assert_eq!(
        r.strip().take_tab_events(),
        [TabEvent::TearOff {
            index: 1,
            position: r.tab
        }]
    );
    assert!(r.selections().is_empty());
    assert_eq!(r.ui.captured(), None);
}

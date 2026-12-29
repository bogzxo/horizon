//! The platform gate is process-wide. Its answer belongs to the current
//! window's input dispatch, including when a callback runs another engine.
use super::GameEngine;
use crate::{
    desktop::PlatformHaptics,
    input::{InputEvent, InputState, MOUSE_BUTTON_SLOTS, MouseButton, Phase, ScrollPhase},
    keys,
};
use std::{cell::Cell, sync::Arc, time::Duration};
use web_time::Instant;
use winit::event::WindowEvent;

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(super) struct Scope(bool);
impl Scope {
    pub(super) fn enter(active: bool) -> Self {
        Self(ACTIVE.replace(active))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

#[derive(Default)]
pub(super) struct Gestures {
    trackpad: Option<Instant>,
    synthetic_keys: Vec<usize>,
}

impl GameEngine {
    /// Keep synthetic keyboard state repairs available to games without
    /// treating a key restored by the window manager as user activation.
    pub(crate) fn route_window_input(
        &mut self,
        event: &WindowEvent,
        scale: f32,
        time: f64,
    ) -> keys::Routed {
        if matches!(
            event,
            WindowEvent::KeyboardInput {
                is_synthetic: true,
                ..
            }
        ) {
            self.haptics.synthetic_keys.push(self.input.events().len());
        }
        // A game may well be crouching with Control, and what holds the pointer is a game too.
        let program = self.config.mode == super::RunMode::Application && !self.scenes.commands.has_pointer;
        let control = cfg!(target_os = "macos") && program && self.input.modifiers.control;
        let turned = self.control_click.turn(event, control);
        let event = turned.as_ref().unwrap_or(event);
        #[cfg(target_os = "macos")]
        let dragged = crate::desktop::mac_frame::dragged().filter(|_| program).map(|by| by * f64::from(scale));
        #[cfg(not(target_os = "macos"))]
        let dragged = None;
        let further = self.past_edge.follow(event, dragged);
        let event = further.as_ref().unwrap_or(event);
        // Pointer positions arrive in physical pixels and the scene thinks in its own units.
        if matches!(event, WindowEvent::Focused(false)) {
            self.layout = Default::default();
        }
        let layout = program.then_some(&mut self.layout);
        keys::route_with(event, scale * self.interface_scale, &mut self.input, time, layout)
    }
}

impl Gestures {
    pub(super) fn new() -> Self {
        // Preserve an application's explicit gate. The default callback holds
        // no engine or window reference and denies outside the current scope.
        if !PlatformHaptics::gate().has_gesture_test() {
            PlatformHaptics::set_gesture_active(Some(Arc::new(|| ACTIVE.get())));
        }
        Self::default()
    }

    pub(super) fn activate(&mut self, input: &InputState) {
        let mut pressed = false;
        for (index, event) in input.events().iter().enumerate() {
            match &event.event {
                InputEvent::Focus(_) => {
                    self.trackpad = None;
                    pressed = false;
                }
                InputEvent::Pointer(p) if p.phase == Phase::Cancel => {
                    self.trackpad = None;
                    pressed = false;
                }
                InputEvent::Pointer(p) if p.phase == Phase::Down => pressed = true,
                InputEvent::Key {
                    down: true,
                    repeat: false,
                    ..
                } if !self.synthetic_keys.contains(&index) => pressed = true,
                InputEvent::Scroll(crate::input::Scroll {
                    phase: ScrollPhase::Touching | ScrollPhase::Released | ScrollPhase::MayBegin,
                    ..
                })
                | InputEvent::Magnify(_)
                | InputEvent::SmartMagnify
                | InputEvent::Swipe(_)
                | InputEvent::Rotate(_)
                | InputEvent::Pressure { stage: 1.., .. }
                | InputEvent::ForceClick => self.trackpad = Some(Instant::now()),
                _ => {}
            }
        }
        self.synthetic_keys.clear();
        if !input.focused {
            self.trackpad = None;
            return;
        }
        let active = pressed
            || input.touch_count() != 0
            || (0..MOUSE_BUTTON_SLOTS)
                .any(|i| input.button(MouseButton::from_value(i as i32)).down)
            || self
                .trackpad
                .is_some_and(|at| at.elapsed() <= Duration::from_millis(100));
        ACTIVE.set(active);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Scene, SceneContext,
        desktop::{
            HapticCapabilities, HapticGate, HapticOutcome, HapticPattern, HapticProvider,
            PlatformError,
        },
        input::{Key, Pointer},
    };
    use glam::Vec2;

    struct Feedback;
    impl HapticProvider for Feedback {
        fn capabilities(&self) -> HapticCapabilities {
            HapticCapabilities::ALL
        }
        fn perform(&self, _: HapticPattern) -> Result<(), PlatformError> {
            Ok(())
        }
    }
    struct Restore(Option<Arc<dyn HapticProvider>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let gate = PlatformHaptics::gate();
            gate.set_provider(self.0.take());
            gate.set_timing(None, HapticGate::DEFAULT_MIN_INTERVAL);
            gate.reset();
        }
    }
    struct Pulse(Option<HapticOutcome>);
    impl Scene for Pulse {
        fn update(&mut self, _: &mut SceneContext<'_>, _: f32) {
            self.0 = Some(PlatformHaptics::perform(HapticPattern::Alignment));
        }
    }
    fn step(
        engine: &mut GameEngine,
        events: impl IntoIterator<Item = InputEvent>,
        expect: HapticOutcome,
    ) {
        for event in events {
            engine.input.push(event);
        }
        engine.tick(0.016);
        assert_eq!(engine.scenes.active::<Pulse>().unwrap().0, Some(expect));
        assert_eq!(
            PlatformHaptics::perform(HapticPattern::Alignment),
            HapticOutcome::NoGesture
        );
    }
    #[test]
    fn host_policy_haptics_deny_outside_input_and_reset_on_focus_loss() {
        use HapticOutcome::{NoGesture, Performed};
        let mut e = GameEngine::default();
        let _restore = Restore(PlatformHaptics::register(Arc::new(Feedback)));
        PlatformHaptics::gate().set_timing(None, Duration::ZERO);
        e.start(Pulse(None));
        step(&mut e, [], NoGesture);
        let touch = |phase| InputEvent::Pointer(Pointer::touch(1, phase, Vec2::ZERO, 1.));
        step(&mut e, [touch(Phase::Down)], Performed);
        step(&mut e, [], Performed);
        step(&mut e, [touch(Phase::Cancel)], NoGesture);
        step(&mut e, [InputEvent::key(Key::Enter, true)], Performed);
        step(&mut e, [], NoGesture);
        step(
            &mut e,
            [InputEvent::Key {
                key: Key::Enter,
                down: true,
                repeat: true,
            }],
            NoGesture,
        );
        step(&mut e, [InputEvent::key(Key::Enter, false)], NoGesture);
        e.haptics.synthetic_keys.push(0);
        step(&mut e, [InputEvent::key(Key::Enter, true)], NoGesture);
        step(
            &mut e,
            [InputEvent::mouse(MouseButton::Left, true, Vec2::ZERO)],
            Performed,
        );
        step(
            &mut e,
            [InputEvent::mouse(MouseButton::Left, false, Vec2::ZERO)],
            NoGesture,
        );
        step(&mut e, [InputEvent::SmartMagnify], Performed);
        e.haptics.trackpad = Some(Instant::now() - Duration::from_secs(1));
        step(&mut e, [], NoGesture);
        step(
            &mut e,
            [
                InputEvent::SmartMagnify,
                touch(Phase::Down),
                InputEvent::Focus(false),
            ],
            NoGesture,
        );
        step(&mut e, [InputEvent::key(Key::Enter, true)], NoGesture);
        step(&mut e, [InputEvent::Focus(true)], NoGesture);
        let _scope = Scope::enter(true);
        e.tick(0.016);
        assert_eq!(e.scenes.active::<Pulse>().unwrap().0, Some(NoGesture));
        assert_eq!(
            PlatformHaptics::perform(HapticPattern::Alignment),
            Performed
        );
        drop(_scope);
        drop(e);
        assert_eq!(
            PlatformHaptics::perform(HapticPattern::Alignment),
            NoGesture
        );
    }
}

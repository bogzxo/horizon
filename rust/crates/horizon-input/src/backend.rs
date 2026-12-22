use glam::Vec2;
use std::fmt;

use crate::{Gamepad, GamepadSnapshot, InputEvent, InputState, Key};
#[cfg(all(
    feature = "hardware",
    not(any(target_os = "android", target_os = "ios"))
))]
use crate::{MotorCommand, MotorTracker};

/// Portable digital/analog action binding for 2D gameplay/UI.
#[derive(Debug, Clone, Default)]
pub struct ActionMap {
    bindings: Vec<ActionBinding>,
}

#[derive(Debug, Clone)]
struct ActionBinding {
    name: String,
    keys: Vec<Key>,
    gamepad_buttons: Vec<crate::GamepadInput>,
}

impl ActionMap {
    pub fn new() -> Self {
        Self::default()
    }

    fn entry(&mut self, name: String) -> &mut ActionBinding {
        if let Some(i) = self.bindings.iter().position(|b| b.name == name) {
            return &mut self.bindings[i];
        }
        self.bindings.push(ActionBinding {
            name,
            keys: Vec::new(),
            gamepad_buttons: Vec::new(),
        });
        self.bindings.last_mut().expect("just pushed")
    }

    pub fn bind_key(&mut self, name: impl Into<String>, key: Key) -> &mut Self {
        let b = self.entry(name.into());
        if !b.keys.contains(&key) {
            b.keys.push(key);
        }
        self
    }

    pub fn bind_gamepad(
        &mut self,
        name: impl Into<String>,
        button: crate::GamepadInput,
    ) -> &mut Self {
        let b = self.entry(name.into());
        if !b.gamepad_buttons.contains(&button) {
            b.gamepad_buttons.push(button);
        }
        self
    }

    /// Moves a key onto exactly one action, the way a "press the key for jump" menu does:
    /// the action's other keys and every other action's claim on this key are dropped.
    pub fn rebind_key(&mut self, name: impl Into<String>, key: Key) -> &mut Self {
        for b in &mut self.bindings {
            b.keys.retain(|&k| k != key);
        }
        let b = self.entry(name.into());
        b.keys.clear();
        b.keys.push(key);
        self
    }

    /// Moves a gamepad input onto exactly one action, replacing what the action had on
    /// gamepads and taking the input from every other action.
    pub fn rebind_gamepad(
        &mut self,
        name: impl Into<String>,
        button: crate::GamepadInput,
    ) -> &mut Self {
        for b in &mut self.bindings {
            b.gamepad_buttons.retain(|&i| i != button);
        }
        let b = self.entry(name.into());
        b.gamepad_buttons.clear();
        b.gamepad_buttons.push(button);
        self
    }

    /// Takes one key off an action, true if it was there.
    pub fn unbind_key(&mut self, name: &str, key: Key) -> bool {
        self.bindings
            .iter_mut()
            .find(|b| b.name == name)
            .is_some_and(|b| {
                let before = b.keys.len();
                b.keys.retain(|&k| k != key);
                b.keys.len() != before
            })
    }

    /// Takes one gamepad input off an action, true if it was there.
    pub fn unbind_gamepad(&mut self, name: &str, button: crate::GamepadInput) -> bool {
        self.bindings
            .iter_mut()
            .find(|b| b.name == name)
            .is_some_and(|b| {
                let before = b.gamepad_buttons.len();
                b.gamepad_buttons.retain(|&i| i != button);
                b.gamepad_buttons.len() != before
            })
    }

    /// Forgets an action altogether, true if it existed.
    pub fn unbind(&mut self, name: &str) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|b| b.name != name);
        self.bindings.len() != before
    }

    /// The names of the actions that have bindings.
    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.bindings.iter().map(|b| b.name.as_str())
    }

    pub fn keys_of(&self, name: &str) -> &[Key] {
        self.find(name).map_or(&[], |b| b.keys.as_slice())
    }

    pub fn gamepad_inputs_of(&self, name: &str) -> &[crate::GamepadInput] {
        self.find(name)
            .map_or(&[], |b| b.gamepad_buttons.as_slice())
    }

    fn find(&self, name: &str) -> Option<&ActionBinding> {
        self.bindings.iter().find(|b| b.name == name)
    }

    pub fn down(&self, name: &str, input: &InputState) -> bool {
        let Some(b) = self.find(name) else {
            return false;
        };
        b.keys.iter().any(|&k| input.down(k))
            || b.gamepad_buttons
                .iter()
                .any(|&btn| input.gamepads.connected().any(|p| p.button(btn).down))
    }

    pub fn pressed(&self, name: &str, input: &InputState) -> bool {
        let Some(b) = self.find(name) else {
            return false;
        };
        b.keys.iter().any(|&k| input.pressed(k))
            || b.gamepad_buttons
                .iter()
                .any(|&btn| input.gamepads.connected().any(|p| p.button(btn).pressed))
    }

    /// Whether an action was let go of this frame by every input that held it.
    pub fn released(&self, name: &str, input: &InputState) -> bool {
        let Some(b) = self.find(name) else {
            return false;
        };
        (b.keys.iter().any(|&k| input.released(k))
            || b.gamepad_buttons
                .iter()
                .any(|&btn| input.gamepads.connected().any(|p| p.button(btn).released)))
            && !self.down(name, input)
    }

    /// How far an action is pressed, 0..=1: a key is all the way, a trigger or a stick
    /// direction is how far it is pulled or pushed (with its dead zone applied), a button
    /// is all the way. The strongest input wins.
    pub fn value(&self, name: &str, input: &InputState) -> f32 {
        let Some(b) = self.find(name) else {
            return 0.;
        };
        if b.keys.iter().any(|&k| input.down(k)) {
            return 1.;
        }
        let mut best = 0f32;
        for pad in input.gamepads.connected() {
            for &btn in &b.gamepad_buttons {
                best = best.max(analog_value(pad, btn));
            }
        }
        best
    }

    pub fn axis(&self, negative: &str, positive: &str, input: &InputState) -> f32 {
        (self.down(positive, input) as i8 - self.down(negative, input) as i8) as f32
    }

    /// Like [`Self::axis`] but analog: a half-pushed stick is half an axis.
    pub fn analog_axis(&self, negative: &str, positive: &str, input: &InputState) -> f32 {
        self.value(positive, input) - self.value(negative, input)
    }

    pub fn direction(
        &self,
        left: &str,
        right: &str,
        down: &str,
        up: &str,
        input: &InputState,
    ) -> Vec2 {
        Vec2::new(self.axis(left, right, input), self.axis(down, up, input)).clamp_length_max(1.0)
    }

    /// Like [`Self::direction`] but analog, never longer than 1.
    pub fn analog_direction(
        &self,
        left: &str,
        right: &str,
        down: &str,
        up: &str,
        input: &InputState,
    ) -> Vec2 {
        Vec2::new(
            self.analog_axis(left, right, input),
            self.analog_axis(down, up, input),
        )
        .clamp_length_max(1.0)
    }
}

fn analog_value(pad: &Gamepad, button: crate::GamepadInput) -> f32 {
    use crate::GamepadInput::*;
    let s = &pad.state;
    match button {
        LeftTrigger => s.left_trigger,
        RightTrigger => s.right_trigger,
        LeftStickUp => s.left_stick.y.max(0.),
        LeftStickDown => (-s.left_stick.y).max(0.),
        LeftStickRight => s.left_stick.x.max(0.),
        LeftStickLeft => (-s.left_stick.x).max(0.),
        RightStickUp => s.right_stick.y.max(0.),
        RightStickDown => (-s.right_stick.y).max(0.),
        RightStickRight => s.right_stick.x.max(0.),
        RightStickLeft => (-s.right_stick.x).max(0.),
        _ => pad.button(button).down as u8 as f32,
    }
}

/// Initialization or polling failure returned by a hardware gamepad backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GamepadBackendError {
    /// Hardware polling is disabled (portable no-hardware mode) or platform API is absent.
    Unavailable(&'static str),
    /// Native `gilrs` backend failed to initialize.
    Init(String),
    /// Browser `navigator.getGamepads()` call failed or was denied.
    Browser(String),
    /// The pad's motors could not be driven (force feedback effect or haptic actuator).
    Haptics(String),
}

impl fmt::Display for GamepadBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "gamepad hardware unavailable: {reason}"),
            Self::Init(err) => write!(f, "gamepad backend initialization failed: {err}"),
            Self::Browser(err) => write!(f, "browser gamepad API error: {err}"),
            Self::Haptics(err) => write!(f, "gamepad vibration failed: {err}"),
        }
    }
}

impl std::error::Error for GamepadBackendError {}

/// Host-driven gamepad polling contract (portable, no platform dependency).
/// Host should poll platform devices each frame and feed snapshots via
/// `InputEvent::GamepadConnected` / `InputEvent::GamepadDisconnected` / `InputEvent::GamepadState`.
///
/// A hardware poller also carries the motors: whatever the game asked of
/// `Gamepad::vibrate` is sent to the device during `poll`.
pub trait GamepadPoller {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32);
    fn name(&self) -> &'static str {
        "noop"
    }
    /// Whether this poller can run the motors of the pad with this id.
    fn supports_vibration(&self, _id: u64) -> bool {
        false
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopGamepadPoller;
impl GamepadPoller for NoopGamepadPoller {
    fn poll(&mut self, _input: &mut InputState, _dt_seconds: f32) {}
    fn name(&self) -> &'static str {
        "noop"
    }
}

/// Runs several pollers in order each frame, e.g. a [`crate::ScriptPlayer`] first (so the
/// script's pad is player one), then the keyboard pad, then real devices.
#[derive(Default)]
pub struct CompositePoller {
    pollers: Vec<Box<dyn GamepadPoller>>,
}

impl CompositePoller {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with(mut self, poller: impl GamepadPoller + 'static) -> Self {
        self.push(poller);
        self
    }
    pub fn push(&mut self, poller: impl GamepadPoller + 'static) -> &mut Self {
        self.pollers.push(Box::new(poller));
        self
    }
    pub fn len(&self) -> usize {
        self.pollers.len()
    }
    pub fn is_empty(&self) -> bool {
        self.pollers.is_empty()
    }
}

impl GamepadPoller for CompositePoller {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32) {
        for poller in &mut self.pollers {
            poller.poll(input, dt_seconds);
        }
    }
    fn name(&self) -> &'static str {
        "composite"
    }
    fn supports_vibration(&self, id: u64) -> bool {
        self.pollers.iter().any(|p| p.supports_vibration(id))
    }
}

/// Native/web host helper: apply a polled snapshot for a connected pad.
pub fn push_gamepad_snapshot(
    input: &mut InputState,
    id: u64,
    name: Option<&str>,
    state: GamepadSnapshot,
) {
    if let Some(name) = name
        && input.gamepads.slot_by_id(id).is_none()
    {
        input.push(InputEvent::GamepadConnected {
            id,
            name: name.to_owned(),
        });
    }
    input.push(InputEvent::GamepadState { id, state });
}

#[cfg(any(feature = "hardware", test))]
fn push_hardware_snapshot(input: &mut InputState, id: u64, name: &str, state: GamepadSnapshot) {
    // A sleeping application can poll many times before the next end_frame.
    // Keep the normalized state current without accumulating identical events.
    let before = input
        .gamepads
        .slot_by_id(id)
        .map(|pad| (pad.state, pad.held_mask()));
    push_gamepad_snapshot(input, id, Some(name), state);
    if before.is_some()
        && before
            == input
                .gamepads
                .slot_by_id(id)
                .map(|pad| (pad.state, pad.held_mask()))
    {
        input.events.pop();
    }
}

// A rejected browser enumeration must not leave an inaccessible device holding buttons.
// Only release IDs previously seen by this backend, preserving injected and keyboard pads.
#[cfg(any(all(target_arch = "wasm32", feature = "hardware"), test))]
fn release_browser_pads(input: &mut InputState, connected: &mut std::collections::BTreeSet<u64>) {
    for id in std::mem::take(connected) {
        push_gamepad_disconnected(input, id);
    }
}

/// Mark a polled pad as disconnected.
pub fn push_gamepad_disconnected(input: &mut InputState, id: u64) {
    input.push(InputEvent::GamepadDisconnected(id));
}

/// Browser navigator.getGamepads host adapter (wasm32).
/// Host passes normalized snapshots obtained from JS; this keeps the Rust side
/// portable and free of web-sys native-only deps.
#[cfg(target_arch = "wasm32")]
pub fn poll_navigator_gamepads<F>(input: &mut InputState, mut read: F)
where
    F: FnMut() -> Vec<(u64, String, Option<GamepadSnapshot>)>,
{
    for (id, name, snapshot) in read() {
        match snapshot {
            Some(state) => push_gamepad_snapshot(input, id, Some(&name), state),
            None => push_gamepad_disconnected(input, id),
        }
    }
}

/// Native host adapter (desktop): host polls real device API (e.g. gilrs/winit raw)
/// and feeds normalized snapshots.
#[cfg(not(target_arch = "wasm32"))]
pub fn poll_native_gamepads<F>(input: &mut InputState, mut read: F)
where
    F: FnMut() -> Vec<(u64, String, Option<GamepadSnapshot>)>,
{
    for (id, name, snapshot) in read() {
        match snapshot {
            Some(state) => push_gamepad_snapshot(input, id, Some(&name), state),
            None => push_gamepad_disconnected(input, id),
        }
    }
}

/// The 15 buttons gilrs names the way an Xbox pad does, as horizon inputs. Triggers and
/// sticks are analog and read separately.
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
const GILRS_BUTTONS: [(gilrs::Button, crate::GamepadInput); 15] = {
    use crate::GamepadInput as G;
    use gilrs::Button as B;
    [
        (B::South, G::A),
        (B::East, G::B),
        (B::West, G::X),
        (B::North, G::Y),
        (B::LeftTrigger, G::LeftBumper),
        (B::RightTrigger, G::RightBumper),
        (B::Select, G::Back),
        (B::Start, G::Start),
        (B::Mode, G::Home),
        (B::LeftThumb, G::LeftStick),
        (B::RightThumb, G::RightStick),
        (B::DPadUp, G::DPadUp),
        (B::DPadRight, G::DPadRight),
        (B::DPadDown, G::DPadDown),
        (B::DPadLeft, G::DPadLeft),
    ]
};

/// What gilrs events say happened to a pad between two polls, so a tap that came and went
/// is not lost.
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
#[derive(Default, Clone, Copy)]
struct Latch {
    buttons: u32,
    left_trigger: f32,
    right_trigger: f32,
}

#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
#[derive(Default)]
struct NativeMotors {
    tracker: MotorTracker,
    effect: Option<gilrs::ff::Effect>,
}

/// Concrete hardware gamepad poller selected by platform & feature flags:
/// - Native + `hardware` feature: real `gilrs` device polling and force feedback
/// - WebAssembly + `hardware` feature: real `web_sys::Navigator::get_gamepads` polling and
///   `Gamepad.vibrationActuator` dual-rumble
/// - Portable no-hardware mode: returns [`GamepadBackendError::Unavailable`] from `try_new`
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
pub struct HardwareGamepadPoller {
    gilrs: gilrs::Gilrs,
    connected: std::collections::BTreeMap<u64, gilrs::GamepadId>,
    latched: std::collections::BTreeMap<u64, Latch>,
    motors: std::collections::BTreeMap<u64, NativeMotors>,
    last_error: Option<GamepadBackendError>,
}

#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
impl HardwareGamepadPoller {
    pub fn try_new() -> Result<Self, GamepadBackendError> {
        let gilrs = gilrs::GilrsBuilder::new()
            .with_default_filters(false)
            .build()
            .map_err(|err| GamepadBackendError::Init(err.to_string()))?;
        Ok(Self {
            gilrs,
            connected: std::collections::BTreeMap::new(),
            latched: std::collections::BTreeMap::new(),
            motors: std::collections::BTreeMap::new(),
            last_error: None,
        })
    }

    /// The latest vibration failure, cleared by the next successful command.
    pub fn last_error(&self) -> Option<&GamepadBackendError> {
        self.last_error.as_ref()
    }

    fn map_button(button: gilrs::Button) -> Option<crate::GamepadInput> {
        GILRS_BUTTONS
            .iter()
            .find(|(b, _)| *b == button)
            .map(|&(_, mapped)| mapped)
    }

    fn clean_axis(v: f32) -> f32 {
        if v.is_finite() {
            v.clamp(-1.0, 1.0)
        } else {
            0.0
        }
    }

    /// Trigger travel 0..=1 from its analog value, else from its digital state, and never
    /// less than the furthest it went since the last poll.
    fn read_trigger(pad: &gilrs::Gamepad<'_>, btn: gilrs::Button, peak: f32) -> f32 {
        let analog = pad
            .button_data(btn)
            .map(|d| d.value())
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(0.0, 1.0));
        let now = analog.unwrap_or(if pad.is_pressed(btn) { 1.0 } else { 0.0 });
        now.max(peak.clamp(0.0, 1.0))
    }

    fn snapshot_of(pad: &gilrs::Gamepad<'_>, latch: Latch) -> GamepadSnapshot {
        use crate::GamepadInput;
        use gilrs::{Axis, Button};

        let mut buttons = latch.buttons;
        for (btn, mapped) in GILRS_BUTTONS {
            if pad.is_pressed(btn) {
                buttons |= mapped.bit();
            }
        }

        let dpad_x = Self::clean_axis(pad.value(Axis::DPadX));
        let dpad_y = Self::clean_axis(pad.value(Axis::DPadY));
        if dpad_x <= -0.5 {
            buttons |= GamepadInput::DPadLeft.bit();
        } else if dpad_x >= 0.5 {
            buttons |= GamepadInput::DPadRight.bit();
        }
        if dpad_y >= 0.5 {
            buttons |= GamepadInput::DPadUp.bit();
        } else if dpad_y <= -0.5 {
            buttons |= GamepadInput::DPadDown.bit();
        }

        GamepadSnapshot {
            buttons,
            left_stick: Vec2::new(
                Self::clean_axis(pad.value(Axis::LeftStickX)),
                Self::clean_axis(pad.value(Axis::LeftStickY)),
            ),
            right_stick: Vec2::new(
                Self::clean_axis(pad.value(Axis::RightStickX)),
                Self::clean_axis(pad.value(Axis::RightStickY)),
            ),
            left_trigger: Self::read_trigger(pad, Button::LeftTrigger2, latch.left_trigger),
            right_trigger: Self::read_trigger(pad, Button::RightTrigger2, latch.right_trigger),
        }
    }

    /// Replaces what a pad's motors are running. `strong` is the left (low frequency)
    /// motor, `weak` the right one. gilrs times effects in 50 ms ticks, rounded up, and the
    /// effect ends by itself, so a stalled host cannot leave a motor running.
    fn apply_motors(
        gilrs: &mut gilrs::Gilrs,
        gid: gilrs::GamepadId,
        slot: &mut Option<gilrs::ff::Effect>,
        cmd: MotorCommand,
    ) -> Result<(), GamepadBackendError> {
        use gilrs::ff::{BaseEffect, BaseEffectType, EffectBuilder, Repeat, Replay, Ticks};
        if let Some(old) = slot.take() {
            let _ = old.stop();
        }
        if cmd.is_stop() {
            return Ok(());
        }
        if !gilrs
            .connected_gamepad(gid)
            .is_some_and(|p| p.is_ff_supported())
        {
            return Err(GamepadBackendError::Unavailable(
                "force feedback is not supported by this gamepad",
            ));
        }
        let play_for = Ticks::from_ms(cmd.millis.max(1));
        let scheduling = Replay {
            play_for,
            ..Default::default()
        };
        let mut builder = EffectBuilder::new();
        if cmd.strong > 0 {
            builder.add_effect(BaseEffect {
                kind: BaseEffectType::Strong {
                    magnitude: cmd.strong,
                },
                scheduling,
                envelope: Default::default(),
            });
        }
        if cmd.weak > 0 {
            builder.add_effect(BaseEffect {
                kind: BaseEffectType::Weak {
                    magnitude: cmd.weak,
                },
                scheduling,
                envelope: Default::default(),
            });
        }
        let effect = builder
            .gamepads(&[gid])
            .repeat(Repeat::For(play_for))
            .finish(gilrs)
            .map_err(|err| GamepadBackendError::Haptics(err.to_string()))?;
        effect
            .play()
            .map_err(|err| GamepadBackendError::Haptics(err.to_string()))?;
        *slot = Some(effect);
        Ok(())
    }
}

#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "hardware"
))]
impl GamepadPoller for HardwareGamepadPoller {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32) {
        self.latched.clear();

        while let Some(ev) = self.gilrs.next_event() {
            let id = usize::from(ev.id) as u64;
            match ev.event {
                gilrs::EventType::Connected => {
                    self.connected.insert(id, ev.id);
                    let name = self.gilrs.gamepad(ev.id).name().to_owned();
                    if input.gamepads.slot_by_id(id).is_none() {
                        input.push(InputEvent::GamepadConnected { id, name });
                    }
                }
                gilrs::EventType::Disconnected => {
                    self.connected.remove(&id);
                    self.latched.remove(&id);
                    self.motors.remove(&id);
                    push_gamepad_disconnected(input, id);
                }
                gilrs::EventType::ButtonPressed(btn, _)
                | gilrs::EventType::ButtonRepeated(btn, _) => {
                    if let Some(mapped) = Self::map_button(btn) {
                        self.latched.entry(id).or_default().buttons |= mapped.bit();
                    }
                }
                gilrs::EventType::ButtonChanged(btn, value, _) if value.is_finite() => {
                    let latch = self.latched.entry(id).or_default();
                    match btn {
                        gilrs::Button::LeftTrigger2 => {
                            latch.left_trigger = latch.left_trigger.max(value)
                        }
                        gilrs::Button::RightTrigger2 => {
                            latch.right_trigger = latch.right_trigger.max(value)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }

        // Catch already-connected devices on first poll or silent drops.
        let mut live_ids = Vec::new();
        for (gid, pad) in self.gilrs.gamepads() {
            if pad.is_connected() {
                let id = usize::from(gid) as u64;
                self.connected.insert(id, gid);
                live_ids.push(id);
            }
        }

        let stale: Vec<u64> = self
            .connected
            .keys()
            .copied()
            .filter(|id| !live_ids.contains(id))
            .collect();
        for id in stale {
            self.connected.remove(&id);
            self.latched.remove(&id);
            self.motors.remove(&id);
            push_gamepad_disconnected(input, id);
        }

        let entries: Vec<(u64, gilrs::GamepadId)> =
            self.connected.iter().map(|(&id, &gid)| (id, gid)).collect();
        for (id, gid) in entries {
            let (name, snapshot, device) = {
                let pad = self.gilrs.gamepad(gid);
                if !pad.is_connected() {
                    continue;
                }
                let latch = self.latched.remove(&id).unwrap_or_default();
                // What the platform knows of the device, kept with its slot for as long as it is there
                let device = input
                    .gamepads
                    .slot_by_id(id)
                    .is_none_or(|p| p.device.is_none())
                    .then(|| crate::GamepadDevice {
                        name: pad.name().to_owned(),
                        os_name: Some(pad.os_name().to_owned()).filter(|n| n != pad.name()),
                        vendor_id: pad.vendor_id(),
                        product_id: pad.product_id(),
                        uuid: Some(pad.uuid()),
                        mapping: pad.map_name().map(str::to_owned),
                        can_vibrate: pad.is_ff_supported(),
                    });
                (pad.name().to_owned(), Self::snapshot_of(&pad, latch), device)
            };
            push_hardware_snapshot(input, id, &name, snapshot);
            if let Some(device) = device {
                input.gamepads.set_device(id, device);
            }
            if let Some(gp) = input.gamepads.by_id_mut(id) {
                let drive = self.motors.entry(id).or_default();
                if let Some(cmd) = drive.tracker.next(gp, dt_seconds) {
                    match Self::apply_motors(&mut self.gilrs, gid, &mut drive.effect, cmd) {
                        Ok(()) => self.last_error = None,
                        Err(err) => self.last_error = Some(err),
                    }
                }
            }
        }
    }

    fn name(&self) -> &'static str {
        "gilrs"
    }

    fn supports_vibration(&self, id: u64) -> bool {
        self.connected.get(&id).is_some_and(|&gid| {
            self.gilrs
                .connected_gamepad(gid)
                .is_some_and(|p| p.is_ff_supported())
        })
    }
}

#[cfg(all(target_arch = "wasm32", feature = "hardware"))]
pub struct HardwareGamepadPoller {
    connected: std::collections::BTreeSet<u64>,
    motors: std::collections::BTreeMap<u64, MotorTracker>,
    last_error: Option<GamepadBackendError>,
}

#[cfg(all(target_arch = "wasm32", feature = "hardware"))]
thread_local! {
    /// A rejected haptic promise (a pad that went away mid-effect) is not an error worth
    /// an unhandled-rejection report.
    static SWALLOW_REJECTION: wasm_bindgen::closure::Closure<dyn FnMut(wasm_bindgen::JsValue)> =
        wasm_bindgen::closure::Closure::new(|_| {});
}

#[cfg(all(target_arch = "wasm32", feature = "hardware"))]
impl HardwareGamepadPoller {
    pub fn try_new() -> Result<Self, GamepadBackendError> {
        let window = web_sys::window().ok_or(GamepadBackendError::Unavailable(
            "browser window unavailable",
        ))?;
        window
            .navigator()
            .get_gamepads()
            .map_err(|err| GamepadBackendError::Browser(format!("{err:?}")))?;
        Ok(Self {
            connected: std::collections::BTreeSet::new(),
            motors: std::collections::BTreeMap::new(),
            last_error: None,
        })
    }

    /// The latest polling or vibration failure, cleared by the next success.
    pub fn last_error(&self) -> Option<&GamepadBackendError> {
        self.last_error.as_ref()
    }

    fn clean_axis(v: f64) -> f32 {
        if v.is_finite() {
            (v as f32).clamp(-1.0, 1.0)
        } else {
            0.0
        }
    }

    /// Calls `target.name(...args)` without needing the method in web-sys, whose haptic
    /// bindings are behind an unstable cfg.
    fn call_method(
        target: &wasm_bindgen::JsValue,
        name: &str,
        args: &[wasm_bindgen::JsValue],
    ) -> Result<wasm_bindgen::JsValue, wasm_bindgen::JsValue> {
        use wasm_bindgen::JsCast;
        let function = js_sys::Reflect::get(target, &wasm_bindgen::JsValue::from_str(name))?
            .dyn_into::<js_sys::Function>()
            .map_err(|_| wasm_bindgen::JsValue::from_str("not a function"))?;
        let list = js_sys::Array::new();
        for arg in args {
            list.push(arg);
        }
        js_sys::Reflect::apply(&function, target, &list)
    }

    /// Plays a dual-rumble effect on the pad's `vibrationActuator`, or resets it on stop.
    /// `strong` is the low-frequency (left) motor, `weak` the high-frequency one.
    fn drive_actuator(
        pad: &wasm_bindgen::JsValue,
        cmd: MotorCommand,
    ) -> Result<(), GamepadBackendError> {
        use wasm_bindgen::JsValue;
        let haptics = |err: JsValue| GamepadBackendError::Haptics(format!("{err:?}"));
        let actuator =
            js_sys::Reflect::get(pad, &JsValue::from_str("vibrationActuator")).map_err(haptics)?;
        if !actuator.is_object() {
            return if cmd.is_stop() {
                Ok(())
            } else {
                Err(GamepadBackendError::Unavailable(
                    "this browser exposes no vibrationActuator for the gamepad",
                ))
            };
        }
        let promise = if cmd.is_stop() {
            Self::call_method(&actuator, "reset", &[])
        } else {
            let params = js_sys::Object::new();
            for (key, value) in [
                ("startDelay", 0.0),
                ("duration", cmd.millis as f64),
                ("weakMagnitude", cmd.weak as f64 / 65535.0),
                ("strongMagnitude", cmd.strong as f64 / 65535.0),
            ] {
                js_sys::Reflect::set(&params, &JsValue::from_str(key), &JsValue::from_f64(value))
                    .map_err(haptics)?;
            }
            Self::call_method(
                &actuator,
                "playEffect",
                &[JsValue::from_str("dual-rumble"), params.into()],
            )
        }
        .map_err(haptics)?;
        if promise.is_object() {
            SWALLOW_REJECTION.with(|swallow| {
                let _ = Self::call_method(&promise, "catch", &[swallow.as_ref().clone()]);
            });
        }
        Ok(())
    }
}

#[cfg(all(target_arch = "wasm32", feature = "hardware"))]
impl GamepadPoller for HardwareGamepadPoller {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32) {
        use crate::GamepadInput;
        use wasm_bindgen::JsCast;

        let Some(window) = web_sys::window() else {
            release_browser_pads(input, &mut self.connected);
            self.motors.clear();
            self.last_error = Some(GamepadBackendError::Unavailable(
                "browser window unavailable",
            ));
            return;
        };
        let array = match window.navigator().get_gamepads() {
            Ok(arr) => arr,
            Err(err) => {
                release_browser_pads(input, &mut self.connected);
                self.motors.clear();
                self.last_error = Some(GamepadBackendError::Browser(format!("{err:?}")));
                return;
            }
        };

        let mut seen = std::collections::BTreeSet::new();
        for idx in 0..array.length() {
            let value = array.get(idx);
            if value.is_null() || value.is_undefined() {
                continue;
            }
            let Ok(pad) = value.dyn_into::<web_sys::Gamepad>() else {
                continue;
            };
            if !pad.connected() {
                continue;
            }

            let id = pad.index() as u64;
            seen.insert(id);
            let name = pad.id();
            self.connected.insert(id);

            let axes = pad.axes();
            let axis = |i: u32| axes.get(i).as_f64().unwrap_or(0.0);
            // W3C Standard Gamepad Y axes report -1.0 for up; Horizon expects +1.0 for up.
            let left_stick = Vec2::new(Self::clean_axis(axis(0)), -Self::clean_axis(axis(1)));
            let right_stick = Vec2::new(Self::clean_axis(axis(2)), -Self::clean_axis(axis(3)));

            let buttons_arr = pad.buttons();
            let read_btn = |i: u32| -> (bool, f32) {
                let raw = buttons_arr.get(i);
                let Ok(btn) = raw.dyn_into::<web_sys::GamepadButton>() else {
                    return (false, 0.0);
                };
                let pressed = btn.pressed();
                let val = btn.value();
                let travel = if val.is_finite() && val > 0.0 {
                    (val as f32).clamp(0.0, 1.0)
                } else if pressed {
                    1.0
                } else {
                    0.0
                };
                (pressed, travel)
            };

            let mut buttons = 0u32;
            let standard_map = [
                (0, GamepadInput::A),
                (1, GamepadInput::B),
                (2, GamepadInput::X),
                (3, GamepadInput::Y),
                (4, GamepadInput::LeftBumper),
                (5, GamepadInput::RightBumper),
                (8, GamepadInput::Back),
                (9, GamepadInput::Start),
                (10, GamepadInput::LeftStick),
                (11, GamepadInput::RightStick),
                (12, GamepadInput::DPadUp),
                (13, GamepadInput::DPadDown),
                (14, GamepadInput::DPadLeft),
                (15, GamepadInput::DPadRight),
                (16, GamepadInput::Home),
            ];
            for (slot, gi) in standard_map {
                let (pressed, _) = read_btn(slot);
                if pressed {
                    buttons |= gi.bit();
                }
            }

            let (_, left_trigger) = read_btn(6);
            let (_, right_trigger) = read_btn(7);

            let snapshot = GamepadSnapshot {
                buttons,
                left_stick,
                right_stick,
                left_trigger,
                right_trigger,
            };
            push_hardware_snapshot(input, id, &name, snapshot);
            if input
                .gamepads
                .slot_by_id(id)
                .is_some_and(|p| p.device.is_none())
            {
                let mut device = crate::GamepadDevice::from_browser_id(&name);
                let pad_js: &wasm_bindgen::JsValue = &pad;
                device.can_vibrate = js_sys::Reflect::get(
                    pad_js,
                    &wasm_bindgen::JsValue::from_str("vibrationActuator"),
                )
                .is_ok_and(|actuator| actuator.is_object());
                input.gamepads.set_device(id, device);
            }
            if let Some(gp) = input.gamepads.by_id_mut(id) {
                let tracker = self.motors.entry(id).or_default();
                if let Some(cmd) = tracker.next(gp, dt_seconds) {
                    let pad_js: &wasm_bindgen::JsValue = &pad;
                    match Self::drive_actuator(pad_js, cmd) {
                        Ok(()) => self.last_error = None,
                        Err(err) => self.last_error = Some(err),
                    }
                }
            }
        }

        let disconnected: Vec<u64> = self
            .connected
            .iter()
            .copied()
            .filter(|id| !seen.contains(id))
            .collect();
        for id in disconnected {
            self.connected.remove(&id);
            self.motors.remove(&id);
            push_gamepad_disconnected(input, id);
        }
    }

    fn name(&self) -> &'static str {
        "web-gamepad"
    }

    fn supports_vibration(&self, id: u64) -> bool {
        use wasm_bindgen::JsCast;
        let Some(window) = web_sys::window() else {
            return false;
        };
        let Ok(array) = window.navigator().get_gamepads() else {
            return false;
        };
        (0..array.length())
            .filter_map(|i| array.get(i).dyn_into::<web_sys::Gamepad>().ok())
            .find(|pad| pad.connected() && pad.index() as u64 == id)
            .is_some_and(|pad| {
                let pad_js: &wasm_bindgen::JsValue = &pad;
                js_sys::Reflect::get(
                    pad_js,
                    &wasm_bindgen::JsValue::from_str("vibrationActuator"),
                )
                .is_ok_and(|a| a.is_object())
            })
    }
}

#[cfg(any(not(feature = "hardware"), target_os = "android", target_os = "ios"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct HardwareGamepadPoller;

#[cfg(any(not(feature = "hardware"), target_os = "android", target_os = "ios"))]
impl HardwareGamepadPoller {
    pub fn try_new() -> Result<Self, GamepadBackendError> {
        Err(GamepadBackendError::Unavailable(
            if cfg!(any(target_os = "android", target_os = "ios")) {
                "physical gamepad polling is unavailable on this mobile platform"
            } else {
                "enable the 'hardware' feature on horizon-input for physical gamepad polling"
            },
        ))
    }

    pub fn last_error(&self) -> Option<&GamepadBackendError> {
        None
    }
}

#[cfg(any(not(feature = "hardware"), target_os = "android", target_os = "ios"))]
impl GamepadPoller for HardwareGamepadPoller {
    fn poll(&mut self, _input: &mut InputState, _dt_seconds: f32) {}

    fn name(&self) -> &'static str {
        "noop"
    }
}

/// Portable wrapper selecting [`HardwareGamepadPoller`] when available, or [`NoopGamepadPoller`].
pub enum PlatformGamepadPoller {
    Hardware(HardwareGamepadPoller),
    Noop(NoopGamepadPoller),
}

impl PlatformGamepadPoller {
    /// Initializes hardware polling, returning any real initialization error.
    pub fn try_new() -> Result<Self, GamepadBackendError> {
        HardwareGamepadPoller::try_new().map(Self::Hardware)
    }

    /// Initializes hardware polling when available, otherwise falls back cleanly to portable no-op mode
    /// while returning any initialization error alongside the fallback poller.
    pub fn new_with_fallback() -> (Self, Option<GamepadBackendError>) {
        match HardwareGamepadPoller::try_new() {
            Ok(hw) => (Self::Hardware(hw), None),
            Err(err) => (Self::Noop(NoopGamepadPoller), Some(err)),
        }
    }

    pub fn is_hardware(&self) -> bool {
        matches!(self, Self::Hardware(_))
    }
}

impl Default for PlatformGamepadPoller {
    fn default() -> Self {
        Self::new_with_fallback().0
    }
}

impl GamepadPoller for PlatformGamepadPoller {
    fn poll(&mut self, input: &mut InputState, dt_seconds: f32) {
        match self {
            Self::Hardware(hw) => hw.poll(input, dt_seconds),
            Self::Noop(noop) => noop.poll(input, dt_seconds),
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::Hardware(hw) => hw.name(),
            Self::Noop(noop) => noop.name(),
        }
    }

    fn supports_vibration(&self, id: u64) -> bool {
        match self {
            Self::Hardware(hw) => hw.supports_vibration(id),
            Self::Noop(noop) => noop.supports_vibration(id),
        }
    }
}

/// Host entry function to create the concrete platform gamepad poller.
pub fn create_gamepad_poller() -> Result<HardwareGamepadPoller, GamepadBackendError> {
    HardwareGamepadPoller::try_new()
}

/// Host entry function to poll a [`GamepadPoller`] into [`InputState`].
pub fn poll_gamepads(poller: &mut dyn GamepadPoller, input: &mut InputState, dt_seconds: f32) {
    poller.poll(input, dt_seconds);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GamepadInput;

    #[test]
    fn denied_enumeration_releases_only_owned_pads_once_and_allows_reconnect() {
        let mut input = InputState::default();
        let mut owned = std::collections::BTreeSet::from([7]);
        for id in [7, 9] {
            push_hardware_snapshot(&mut input, id, "pad", GamepadSnapshot::default());
        }
        input.end_frame();
        release_browser_pads(&mut input, &mut owned);
        release_browser_pads(&mut input, &mut owned);
        assert_eq!(input.events().len(), 1);
        assert!(input.gamepads.slot_by_id(7).is_none());
        assert!(input.gamepads.slot_by_id(9).is_some());
        push_hardware_snapshot(&mut input, 7, "pad", GamepadSnapshot::default());
        assert!(input.gamepads.slot_by_id(7).is_some());
    }
    #[test]
    fn polling_a_stationary_pad_does_not_queue_idle_events() {
        let mut input = InputState::default();
        push_hardware_snapshot(&mut input, 1, "pad", GamepadSnapshot::default());
        input.end_frame();
        for _ in 0..120 {
            push_hardware_snapshot(&mut input, 1, "pad", GamepadSnapshot::default());
        }
        assert!(input.events().is_empty());
        push_hardware_snapshot(
            &mut input,
            1,
            "pad",
            GamepadSnapshot::holding(&[GamepadInput::A]),
        );
        assert_eq!(input.events().len(), 1);
    }
    #[test]
    fn action_map_combines_keyboard_and_gamepad() {
        let mut actions = ActionMap::new();
        actions
            .bind_key("jump", Key::Space)
            .bind_gamepad("jump", GamepadInput::A);

        let mut input = InputState::default();
        assert!(!actions.down("jump", &input));

        push_gamepad_snapshot(
            &mut input,
            1,
            Some("Xbox"),
            GamepadSnapshot::holding(&[GamepadInput::A]),
        );
        assert!(actions.pressed("jump", &input));
        assert!(actions.down("jump", &input));

        input.end_frame();
        assert!(!actions.pressed("jump", &input));
        assert!(actions.down("jump", &input));

        push_gamepad_disconnected(&mut input, 1);
        assert!(!actions.down("jump", &input));
    }

    #[test]
    fn rebinding_and_analog_values() {
        let mut actions = ActionMap::new();
        actions
            .bind_key("jump", Key::Space)
            .bind_gamepad("fire", GamepadInput::RightTrigger)
            .rebind_key("fire", Key::Space);
        assert!(actions.keys_of("jump").is_empty());
        assert_eq!(actions.keys_of("fire"), &[Key::Space]);
        let mut input = InputState::default();
        push_gamepad_snapshot(
            &mut input,
            1,
            Some("pad"),
            GamepadSnapshot {
                right_trigger: 0.6,
                ..Default::default()
            },
        );
        assert!((actions.value("fire", &input) - 0.6).abs() < 1e-6);
        assert!(actions.unbind("fire") && !actions.unbind("fire"));
    }

    #[test]
    fn composite_runs_every_poller_in_order() {
        use crate::{InputScript, KeyboardGamepad, ScriptPlayer};
        let mut script = InputScript::new();
        script.tap(0., GamepadInput::A);
        let mut poller = CompositePoller::new()
            .with(ScriptPlayer::new(script))
            .with(KeyboardGamepad::new());
        let mut input = InputState::default();
        poll_gamepads(&mut poller, &mut input, 0.016);
        assert_eq!(poller.len(), 2);
        assert_eq!(input.gamepads.connected().count(), 2);
        assert_eq!(input.gamepads.first().unwrap().id, ScriptPlayer::GAMEPAD_ID);
    }
}

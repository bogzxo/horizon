//! Translation of winit window events into Horizon input, shared by the primary
//! window and secondary windows so both route events identically.
use glam::Vec2;
use horizon_input::{
    InputEvent as Input, InputState, Key, Modifiers, MouseButton, Phase, Pointer, Scroll,
    ScrollPhase, ScrollUnit,
};
use winit::event::{ElementState, Ime, MouseScrollDelta, TouchPhase, WindowEvent};
use winit::keyboard::{KeyCode, PhysicalKey};

/// What `route_input` did with a window event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Routed {
    /// The event was input and has been pushed to the `InputState`.
    pub handled: bool,
    /// The user asked to paste. The host owns the clipboard and answers with `Input::Paste`.
    pub paste: bool,
}

/// What the keyboard and the input method of a window say, without the window system's
/// own types, so that a test can type with [`GameEngine::push_typed`](crate::GameEngine::push_typed)
/// along the path a window's events take.
#[derive(Clone, Copy, Debug)]
pub enum Typed<'a> {
    /// A key went down or up. `text` is what it typed, if anything: on Windows the
    /// characters of its `WM_CHAR` messages, with a dead key's accent already on them.
    Key {
        key: Key,
        down: bool,
        repeat: bool,
        text: Option<&'a str>,
    },
    /// The input method finished a word.
    Commit(&'a str),
    /// The input method is composing: the text so far and the caret in it, in bytes.
    Preedit(&'a str, Option<(usize, usize)>),
    /// The input method was closed.
    ImeClosed,
}

/// Pushes what was typed into `input`. True when it asks to paste.
pub(crate) fn route_typed(typed: Typed<'_>, input: &mut InputState, time: f64) -> bool {
    match typed {
        Typed::Key {
            key,
            down,
            repeat,
            text,
        } => {
            input.push_at(time, Input::Key { key, down, repeat });
            let mods = input.modifiers;
            if down
                && !mods.super_key
                && (!mods.control || mods.alt)
                && let Some(text) = text
            {
                let printable: String = text.chars().filter(|c| !c.is_control()).collect();
                if !printable.is_empty() {
                    input.push_at(time, Input::Text(printable))
                }
            }
            return down && mods.primary() && key == Key::V && !mods.alt && !repeat;
        }
        Typed::Commit(text) => input.push_at(time, Input::Text(text.to_owned())),
        Typed::Preedit(text, cursor) => input.push_at(
            time,
            Input::Composition {
                text: text.to_owned(),
                cursor: cursor.and_then(|(a, b)| {
                    (text.is_char_boundary(a) && text.is_char_boundary(b))
                        .then_some(a.min(b)..a.max(b))
                }),
            },
        ),
        Typed::ImeClosed => input.push_at(
            time,
            Input::Composition {
                text: String::new(),
                cursor: None,
            },
        ),
    }
    false
}

/// A Mac's mouse and trackpad have one button for most people, and the right one is Control with it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ControlClick {
    held: bool,
}

impl ControlClick {
    /// The press or release of the right button that one of the left button stands for while `control` is held.
    /// A press that began as the right button's ends as its, whether or not Control is still held.
    pub(crate) fn turn(&mut self, event: &WindowEvent, control: bool) -> Option<WindowEvent> {
        use winit::event::MouseButton::{Left, Right};
        match event {
            WindowEvent::MouseInput { device_id, state, button: Left } => {
                let pressed = *state == ElementState::Pressed;
                let turns = if pressed { control } else { self.held };
                self.held = pressed && turns;
                turns.then_some(WindowEvent::MouseInput { device_id: *device_id, state: *state, button: Right })
            }
            WindowEvent::Focused(false) => {
                self.held = false;
                None
            }
            _ => None,
        }
    }
}

/// Lets a drag with the right or the middle button go on where the pointer stops at the edge of the screen, for those look
/// around and move a scene along. The mouse still says how far it went, and the pointer is taken to be that much further.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PastEdge {
    /// How many of the two buttons are down.
    held: u32,
    /// Where the pointer was the last time in the drag.
    last: Option<glam::DVec2>,
    further: glam::DVec2,
}

impl PastEdge {
    /// The motion of the pointer as if the screen had no edge, `None` where it is what the system says. `dragged` is how far the
    /// mouse went with this event, in the units of its position. Without it nothing is changed.
    pub(crate) fn follow(&mut self, event: &WindowEvent, dragged: Option<glam::DVec2>) -> Option<WindowEvent> {
        use winit::event::MouseButton::{Middle, Right};
        match event {
            WindowEvent::MouseInput { state, button: Right | Middle, .. } => {
                self.held = if *state == ElementState::Pressed { self.held + 1 } else { self.held.saturating_sub(1) };
                if self.held == 0 {
                    *self = Self::default();
                }
                None
            }
            WindowEvent::Focused(false) => {
                *self = Self::default();
                None
            }
            WindowEvent::CursorMoved { device_id, position } if self.held > 0 => {
                let at = glam::DVec2::new(position.x, position.y);
                if let (Some(last), Some(by)) = (self.last.replace(at), dragged) {
                    // Each direction for itself: along an edge the pointer goes on.
                    let stands = (at - last).abs().cmplt(glam::DVec2::splat(0.01));
                    self.further += glam::DVec2::select(stands, by, glam::DVec2::ZERO);
                }
                let at = at + self.further;
                (self.further != glam::DVec2::ZERO).then_some(WindowEvent::CursorMoved {
                    device_id: *device_id,
                    position: winit::dpi::PhysicalPosition::new(at.x, at.y),
                })
            }
            _ => None,
        }
    }
}

/// What keys mean by the layout of the keyboard, for shortcuts. A key is told by its place, which a game wants: W, A, S
/// and D are in a block on every keyboard. A shortcut goes by the letter on the key. Where Y stands on an English
/// keyboard a German one has Z, and Undo is what is printed there.
#[derive(Clone, Debug, Default)]
pub(crate) struct Layout {
    /// The keys that went down last as another one than their place says. They go up as that one.
    down: Vec<(Key, Key)>,
}

impl Layout {
    /// What the key at `place` stands for, when `printed` is what it types by itself. `shortcut` says that it is held
    /// with a modifier in a program.
    fn meant(&mut self, place: Key, pressed: bool, shortcut: bool, printed: Option<char>) -> Key {
        if !pressed {
            // Let go, or held and repeating.
            return self.down.iter().find(|(at, _)| *at == place).map_or(place, |(_, meant)| *meant);
        }
        self.down.retain(|(at, _)| *at != place);
        let meant = printed.filter(|_| shortcut).and_then(|sign| printed_key(place, sign)).unwrap_or(place);
        if meant != place {
            self.down.push((place, meant));
        }
        meant
    }
}

/// The key a sign is on where shortcuts were thought up, if the key at `place` is to be that one.
fn printed_key(place: Key, sign: char) -> Option<Key> {
    let letter = |key: Key| (Key::A as i32..=Key::Z as i32).contains(&(key as i32));
    let sign = sign.to_ascii_lowercase();
    if sign.is_ascii_lowercase() {
        const LETTERS: [Key; 26] = [
            Key::A, Key::B, Key::C, Key::D, Key::E, Key::F, Key::G, Key::H, Key::I, Key::J, Key::K, Key::L, Key::M,
            Key::N, Key::O, Key::P, Key::Q, Key::R, Key::S, Key::T, Key::U, Key::V, Key::W, Key::X, Key::Y, Key::Z,
        ];
        return Some(LETTERS[(sign as u8 - b'a') as usize]);
    }
    let signs = [Key::Comma, Key::Period, Key::Semicolon, Key::Apostrophe, Key::LeftBracket, Key::RightBracket,
        Key::BackSlash, Key::Minus, Key::Equal, Key::GraveAccent];
    // The slash stays where it is. Many layouts have it over a digit only, and nothing would be left for its shortcuts.
    if !letter(place) && !signs.contains(&place) {
        return None;
    }
    Some(match sign {
        ',' => Key::Comma,
        '.' => Key::Period,
        ';' => Key::Semicolon,
        '\'' => Key::Apostrophe,
        '[' => Key::LeftBracket,
        ']' => Key::RightBracket,
        '\\' => Key::BackSlash,
        '/' => Key::Slash,
        '-' => Key::Minus,
        '=' | '+' => Key::Equal,
        '`' => Key::GraveAccent,
        _ => return None,
    })
}

/// What a key types with nothing held.
fn printed(event: &winit::event::KeyEvent) -> Option<char> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    let named = winit::platform::modifier_supplement::KeyEventExtModifierSupplement::key_without_modifiers(event);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let named = event.logical_key.clone();
    let winit::keyboard::Key::Character(text) = named else { return None };
    let mut signs = text.chars();
    signs.next().filter(|_| signs.next().is_none())
}

fn scroll_phase(unit: ScrollUnit, phase: TouchPhase) -> ScrollPhase {
    if unit == ScrollUnit::Lines {
        return ScrollPhase::None;
    }
    #[cfg(target_os = "macos")]
    if let Some(phase) = crate::desktop::mac_frame::scroll_phase() {
        return phase;
    }
    match phase {
        TouchPhase::Started => ScrollPhase::MayBegin,
        TouchPhase::Moved => ScrollPhase::Touching,
        TouchPhase::Cancelled | TouchPhase::Ended => ScrollPhase::Released,
    }
}

/// Pushes the input carried by `event` into `input`, stamped with `time`.
/// Lifecycle events (close, resize, focus of the surface, files) are not input and
/// return `Routed::default()` for the host to handle.
pub(crate) fn route_input(event: &WindowEvent, scale: f32, input: &mut InputState, time: f64) -> Routed {
    route_with(event, scale, input, time, None)
}

/// [`route_input`] for a program, whose shortcuts go by what is printed on the keys.
pub(crate) fn route_with(
    event: &WindowEvent,
    scale: f32,
    input: &mut InputState,
    time: f64,
    layout: Option<&mut Layout>,
) -> Routed {
    let scale = if scale.is_finite() && scale > 0. {
        scale
    } else {
        1.
    };
    let logical = |x: f64, y: f64| Vec2::new(x as f32, y as f32) / scale;
    let down = |s: ElementState| s == ElementState::Pressed;
    let mut paste = false;
    match event {
        WindowEvent::Focused(value) => input.push_at(time, Input::Focus(*value)),
        WindowEvent::ModifiersChanged(m) => {
            let m = m.state();
            input.push_at(
                time,
                Input::Modifiers(Modifiers {
                    control: m.control_key(),
                    alt: m.alt_key(),
                    shift: m.shift_key(),
                    super_key: m.super_key(),
                }),
            )
        }
        WindowEvent::KeyboardInput { event, .. } => {
            let place = match event.physical_key {
                PhysicalKey::Code(code) => key(code),
                _ => Key::Unknown,
            };
            let mods = input.modifiers;
            let shortcut = mods.control || mods.super_key || mods.alt;
            let key = match layout {
                Some(layout) if place != Key::Unknown => {
                    layout.meant(place, down(event.state) && !event.repeat, shortcut, printed(event))
                }
                _ => place,
            };
            paste = route_typed(
                Typed::Key {
                    key,
                    down: down(event.state),
                    repeat: event.repeat,
                    text: event.text.as_deref(),
                },
                input,
                time,
            )
        }
        WindowEvent::Ime(Ime::Commit(text)) => {
            route_typed(Typed::Commit(text), input, time);
        }
        WindowEvent::Ime(Ime::Preedit(text, cursor)) => {
            route_typed(Typed::Preedit(text, *cursor), input, time);
        }
        WindowEvent::Ime(Ime::Disabled) => {
            route_typed(Typed::ImeClosed, input, time);
        }
        WindowEvent::CursorMoved { position, .. } => {
            input.push_at(time, Input::moved(logical(position.x, position.y)))
        }
        WindowEvent::CursorEntered { .. } => input.pointer_entered(),
        WindowEvent::CursorLeft { .. } => input.pointer_left(),
        WindowEvent::MouseInput { state, button, .. } => {
            use winit::event::MouseButton as M;
            let b = match button {
                M::Left => MouseButton::Left,
                M::Middle => MouseButton::Middle,
                M::Right => MouseButton::Right,
                M::Back => MouseButton::Button4,
                M::Forward => MouseButton::Button5,
                M::Other(n) => MouseButton::from_value(*n as i32),
            };
            let at = input.mouse;
            input.push_at(time, Input::mouse(b, down(*state), at))
        }
        WindowEvent::MouseWheel { delta, phase, .. } => {
            let (delta, unit) = match delta {
                MouseScrollDelta::LineDelta(x, y) => (Vec2::new(*x, *y), ScrollUnit::Lines),
                MouseScrollDelta::PixelDelta(d) => (logical(d.x, d.y), ScrollUnit::Pixels),
            };
            input.push_at(
                time,
                Input::Scroll(Scroll {
                    delta,
                    unit,
                    phase: scroll_phase(unit, *phase),
                }),
            )
        }
        WindowEvent::Touch(t) => {
            let phase = match t.phase {
                TouchPhase::Started => Phase::Down,
                TouchPhase::Moved => Phase::Move,
                TouchPhase::Ended => Phase::Up,
                TouchPhase::Cancelled => Phase::Cancel,
            };
            input.push_at(
                time,
                Input::Pointer(Pointer::touch(
                    t.id,
                    phase,
                    logical(t.location.x, t.location.y),
                    t.force.map_or(1., |f| f.normalized() as f32),
                )),
            )
        }
        WindowEvent::PinchGesture { delta, .. } => {
            input.push_at(time, Input::Magnify(*delta as f32))
        }
        WindowEvent::PanGesture { delta, .. } => {
            input.push_at(time, Input::Swipe(Vec2::new(delta.x, delta.y) / scale))
        }
        WindowEvent::RotationGesture { delta, .. } => input.push_at(time, Input::Rotate(*delta)),
        WindowEvent::DoubleTapGesture { .. } => input.push_at(time, Input::SmartMagnify),
        WindowEvent::TouchpadPressure {
            pressure, stage, ..
        } => input.push_at(
            time,
            Input::Pressure {
                pressure: *pressure,
                stage: (*stage).clamp(0, 2) as u8,
            },
        ),
        _ => return Routed::default(),
    }
    Routed {
        handled: true,
        paste,
    }
}

/// The pointer a UI asks for, as winit names it.
pub(crate) fn cursor_icon(cursor: horizon_ui::Cursor) -> winit::window::CursorIcon {
    use horizon_ui::Cursor as C;
    use winit::window::CursorIcon as I;
    match cursor {
        C::Default => I::Default,
        C::Pointer => I::Pointer,
        C::Text => I::Text,
        C::Crosshair => I::Crosshair,
        C::Move => I::Move,
        C::Grab => I::Grab,
        C::Grabbing => I::Grabbing,
        C::NotAllowed => I::NotAllowed,
        C::Wait => I::Wait,
        C::Progress => I::Progress,
        C::Help => I::Help,
        C::ResizeHorizontal => I::EwResize,
        C::ResizeVertical => I::NsResize,
        C::ResizeNwSe => I::NwseResize,
        C::ResizeNeSw => I::NeswResize,
        C::ZoomIn => I::ZoomIn,
        C::ZoomOut => I::ZoomOut,
        #[allow(unreachable_patterns)]
        _ => I::Default,
    }
}

/// Conversion between physical winit keys and Horizon binding identifiers.
pub fn key(code: KeyCode) -> Key {
    match code {
        KeyCode::Space => Key::Space,
        KeyCode::Quote => Key::Apostrophe,
        KeyCode::Comma => Key::Comma,
        KeyCode::Minus => Key::Minus,
        KeyCode::Period => Key::Period,
        KeyCode::Slash => Key::Slash,
        KeyCode::Digit0 => Key::Number0,
        KeyCode::Digit1 => Key::Number1,
        KeyCode::Digit2 => Key::Number2,
        KeyCode::Digit3 => Key::Number3,
        KeyCode::Digit4 => Key::Number4,
        KeyCode::Digit5 => Key::Number5,
        KeyCode::Digit6 => Key::Number6,
        KeyCode::Digit7 => Key::Number7,
        KeyCode::Digit8 => Key::Number8,
        KeyCode::Digit9 => Key::Number9,
        KeyCode::Semicolon => Key::Semicolon,
        KeyCode::Equal => Key::Equal,
        KeyCode::KeyA => Key::A,
        KeyCode::KeyB => Key::B,
        KeyCode::KeyC => Key::C,
        KeyCode::KeyD => Key::D,
        KeyCode::KeyE => Key::E,
        KeyCode::KeyF => Key::F,
        KeyCode::KeyG => Key::G,
        KeyCode::KeyH => Key::H,
        KeyCode::KeyI => Key::I,
        KeyCode::KeyJ => Key::J,
        KeyCode::KeyK => Key::K,
        KeyCode::KeyL => Key::L,
        KeyCode::KeyM => Key::M,
        KeyCode::KeyN => Key::N,
        KeyCode::KeyO => Key::O,
        KeyCode::KeyP => Key::P,
        KeyCode::KeyQ => Key::Q,
        KeyCode::KeyR => Key::R,
        KeyCode::KeyS => Key::S,
        KeyCode::KeyT => Key::T,
        KeyCode::KeyU => Key::U,
        KeyCode::KeyV => Key::V,
        KeyCode::KeyW => Key::W,
        KeyCode::KeyX => Key::X,
        KeyCode::KeyY => Key::Y,
        KeyCode::KeyZ => Key::Z,
        KeyCode::BracketLeft => Key::LeftBracket,
        KeyCode::Backslash => Key::BackSlash,
        KeyCode::BracketRight => Key::RightBracket,
        KeyCode::Backquote => Key::GraveAccent,
        KeyCode::IntlBackslash => Key::World1,
        KeyCode::IntlRo => Key::World2,
        KeyCode::Escape => Key::Escape,
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::ArrowRight => Key::Right,
        KeyCode::ArrowLeft => Key::Left,
        KeyCode::ArrowDown => Key::Down,
        KeyCode::ArrowUp => Key::Up,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::CapsLock => Key::CapsLock,
        KeyCode::ScrollLock => Key::ScrollLock,
        KeyCode::NumLock => Key::NumLock,
        KeyCode::PrintScreen => Key::PrintScreen,
        KeyCode::Pause => Key::Pause,
        KeyCode::F1 => Key::F1,
        KeyCode::F2 => Key::F2,
        KeyCode::F3 => Key::F3,
        KeyCode::F4 => Key::F4,
        KeyCode::F5 => Key::F5,
        KeyCode::F6 => Key::F6,
        KeyCode::F7 => Key::F7,
        KeyCode::F8 => Key::F8,
        KeyCode::F9 => Key::F9,
        KeyCode::F10 => Key::F10,
        KeyCode::F11 => Key::F11,
        KeyCode::F12 => Key::F12,
        KeyCode::F13 => Key::F13,
        KeyCode::F14 => Key::F14,
        KeyCode::F15 => Key::F15,
        KeyCode::F16 => Key::F16,
        KeyCode::F17 => Key::F17,
        KeyCode::F18 => Key::F18,
        KeyCode::F19 => Key::F19,
        KeyCode::F20 => Key::F20,
        KeyCode::F21 => Key::F21,
        KeyCode::F22 => Key::F22,
        KeyCode::F23 => Key::F23,
        KeyCode::F24 => Key::F24,
        KeyCode::F25 => Key::F25,
        KeyCode::Numpad0 => Key::Keypad0,
        KeyCode::Numpad1 => Key::Keypad1,
        KeyCode::Numpad2 => Key::Keypad2,
        KeyCode::Numpad3 => Key::Keypad3,
        KeyCode::Numpad4 => Key::Keypad4,
        KeyCode::Numpad5 => Key::Keypad5,
        KeyCode::Numpad6 => Key::Keypad6,
        KeyCode::Numpad7 => Key::Keypad7,
        KeyCode::Numpad8 => Key::Keypad8,
        KeyCode::Numpad9 => Key::Keypad9,
        KeyCode::NumpadDecimal => Key::KeypadDecimal,
        KeyCode::NumpadDivide => Key::KeypadDivide,
        KeyCode::NumpadMultiply => Key::KeypadMultiply,
        KeyCode::NumpadSubtract => Key::KeypadSubtract,
        KeyCode::NumpadAdd => Key::KeypadAdd,
        KeyCode::NumpadEnter => Key::KeypadEnter,
        KeyCode::NumpadEqual => Key::KeypadEqual,
        KeyCode::ShiftLeft => Key::ShiftLeft,
        KeyCode::ControlLeft => Key::ControlLeft,
        KeyCode::AltLeft => Key::AltLeft,
        KeyCode::SuperLeft => Key::SuperLeft,
        KeyCode::ShiftRight => Key::ShiftRight,
        KeyCode::ControlRight => Key::ControlRight,
        KeyCode::AltRight => Key::AltRight,
        KeyCode::SuperRight => Key::SuperRight,
        KeyCode::ContextMenu => Key::Menu,
        _ => Key::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::{
        dpi::PhysicalPosition,
        event::{DeviceId, Force, Touch},
    };
    #[test]
    fn pressure_click_is_an_edge_and_rotation_accumulates_until_end_of_frame() {
        let mut input = InputState::default();
        let pressure = |stage| WindowEvent::TouchpadPressure {
            device_id: DeviceId::dummy(),
            pressure: 1.2,
            stage,
        };
        route_input(&pressure(2), 1., &mut input, 0.);
        assert!(input.gestures().force_click());
        assert_eq!(input.gestures().pressure(), 1.);
        input.end_frame();
        route_input(&pressure(2), 1., &mut input, 1.);
        assert!(!input.gestures().force_click());
        for delta in [12., -4.] {
            route_input(
                &WindowEvent::RotationGesture {
                    device_id: DeviceId::dummy(),
                    delta,
                    phase: TouchPhase::Moved,
                },
                2.,
                &mut input,
                1.,
            );
        }
        assert_eq!(input.gestures().rotation(), 8.);
        route_input(&WindowEvent::Focused(false), 1., &mut input, 2.);
        assert_eq!(input.gestures().pressure_stage(), 0);
        input.end_frame();
        assert_eq!(input.gestures().rotation(), 0.);
        route_input(&pressure(2), 1., &mut input, 3.);
        assert!(input.gestures().force_click());
    }
    #[test]
    fn changing_scale_rebases_motion_without_manufacturing_a_drag() {
        let mut e = crate::GameEngine::new(Default::default());
        e.resize([800, 600], 1.);
        let cursor = |x| WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, 100.),
        };
        route_input(&cursor(200.), 1., &mut e.input, 0.);
        e.resize([800, 600], 2.);
        route_input(&cursor(200.), 2., &mut e.input, 1.);
        assert_eq!(e.input.mouse_delta, Vec2::ZERO);
        e.resize([900, 600], 2.);
        route_input(&cursor(206.), 2., &mut e.input, 2.);
        assert_eq!(e.input.mouse_delta, Vec2::new(3., 0.));
    }
    #[test]
    fn a_pointer_that_left_the_window_is_away_unless_a_button_holds_it() {
        use winit::event::MouseButton as M;
        let mut input = InputState::default();
        let mut send = |event: &WindowEvent| {
            assert!(route_input(event, 1., &mut input, 0.).handled);
            (input.is_pointer_away(), input.mouse)
        };
        let device_id = DeviceId::dummy();
        let to = |x| WindowEvent::CursorMoved { device_id, position: PhysicalPosition::new(x, 100.) };
        let button = |state| WindowEvent::MouseInput { device_id, state, button: M::Left };
        let left = WindowEvent::CursorLeft { device_id };
        assert_eq!(send(&to(200.)), (false, Vec2::new(200., 100.)));
        assert_eq!(send(&left), (true, Vec2::new(200., 100.)));
        assert!(!send(&to(300.)).0);
        // A drag goes on outside, and only its end leaves nothing under the pointer.
        assert!(!send(&button(ElementState::Pressed)).0);
        assert!(!send(&left).0);
        assert_eq!(send(&to(-50.)), (false, Vec2::new(-50., 100.)));
        assert!(send(&button(ElementState::Released)).0);
        assert!(!send(&to(5.)).0);
        // One that came back before its end does.
        send(&button(ElementState::Pressed));
        send(&left);
        send(&WindowEvent::CursorEntered { device_id });
        assert!(!send(&button(ElementState::Released)).0);
    }
    #[test]
    fn a_look_goes_on_where_the_pointer_stops_at_the_edge_of_the_screen() {
        use glam::DVec2;
        use winit::event::MouseButton as M;
        let device_id = DeviceId::dummy();
        let press = |state, button| WindowEvent::MouseInput { device_id, state, button };
        let to = |x, y| WindowEvent::CursorMoved { device_id, position: PhysicalPosition::new(x, y) };
        let place = |event: Option<WindowEvent>| match event {
            Some(WindowEvent::CursorMoved { position, .. }) => Some((position.x, position.y)),
            _ => None,
        };
        let by = |x, y| Some(DVec2::new(x, y));
        let mut edge = PastEdge::default();
        assert_eq!(place(edge.follow(&to(990., 50.), by(10., 0.))), None, "no button is down");
        for button in [M::Right, M::Middle] {
            edge.follow(&press(ElementState::Pressed, button), None);
            assert_eq!(place(edge.follow(&to(1000., 50.), by(10., 0.))), None);
            assert_eq!(place(edge.follow(&to(1000., 53.), by(8., 3.))), Some((1008., 53.)), "only to the side it stands");
            assert_eq!(place(edge.follow(&to(1000., 53.), by(5., 0.))), Some((1013., 53.)));
            assert_eq!(place(edge.follow(&to(996., 53.), by(-4., 0.))), Some((1009., 53.)), "the way back is no jump");
            assert_eq!(place(edge.follow(&to(996., 53.), None)), Some((1009., 53.)));
            edge.follow(&press(ElementState::Released, button), None);
            assert_eq!(place(edge.follow(&to(996., 53.), by(5., 0.))), None);
        }
        // The left button selects and drags things, which stay where the pointer is.
        edge.follow(&press(ElementState::Pressed, M::Left), None);
        edge.follow(&to(1000., 50.), by(4., 0.));
        assert_eq!(place(edge.follow(&to(1000., 50.), by(5., 0.))), None);
        // A release that another window got.
        edge.follow(&press(ElementState::Pressed, M::Right), None);
        edge.follow(&WindowEvent::Focused(false), None);
        edge.follow(&to(1000., 50.), by(4., 0.));
        assert_eq!(place(edge.follow(&to(1000., 50.), by(5., 0.))), None);
    }
    #[test]
    fn control_and_a_click_are_the_right_button_from_the_press_to_the_release() {
        use winit::event::MouseButton as M;
        let (mut turn, mut input) = (ControlClick::default(), InputState::default());
        let mut send = |state, control: bool| {
            input.end_frame();
            let event = WindowEvent::MouseInput { device_id: DeviceId::dummy(), state, button: M::Left };
            let turned = turn.turn(&event, control);
            route_input(turned.as_ref().unwrap_or(&event), 1., &mut input, 0.);
            (input.button(MouseButton::Left), input.button(MouseButton::Right))
        };
        let (left, right) = send(ElementState::Pressed, true);
        assert!(right.pressed && !left.pressed);
        // Control was let go of first.
        let (left, right) = send(ElementState::Released, false);
        assert!(right.released && !left.released);
        // And a press without it stays the left button's when Control comes down before the release.
        let (left, right) = send(ElementState::Pressed, false);
        assert!(left.pressed && !right.pressed);
        let (left, right) = send(ElementState::Released, true);
        assert!(left.released && !right.released);
    }
    #[test]
    fn a_shortcut_is_the_letter_on_the_key_and_a_game_has_its_place() {
        let mut layout = Layout::default();
        // A German keyboard, whose Z is where an English one has Y.
        assert_eq!(layout.meant(Key::Y, true, true, Some('z')), Key::Z);
        // Command goes up first, the key is still the one that went down.
        assert_eq!(layout.meant(Key::Y, false, false, Some('z')), Key::Z);
        assert_eq!(layout.meant(Key::Y, true, false, Some('z')), Key::Y);
        // And one that is down stays itself when Command joins it.
        assert_eq!(layout.meant(Key::Y, false, true, Some('z')), Key::Y);
        let mut held = |place, sign| layout.meant(place, true, true, sign);
        // Its slash is over the 7, so the comment stays on the key beside the right Shift.
        assert_eq!(held(Key::Slash, Some('-')), Key::Slash);
        assert_eq!(held(Key::RightBracket, Some('+')), Key::Equal);
        assert_eq!(held(Key::Semicolon, Some('\u{f6}')), Key::Semicolon);
        // A French one.
        assert_eq!(held(Key::Q, Some('a')), Key::A);
        assert_eq!(held(Key::Semicolon, Some('m')), Key::M);
        assert_eq!(held(Key::M, Some(',')), Key::Comma);
        assert_eq!(held(Key::Number1, Some('&')), Key::Number1);
        // Russian, and keys that type nothing.
        assert_eq!(held(Key::S, Some('\u{44b}')), Key::S);
        assert_eq!(held(Key::Left, None), Key::Left);
        assert_eq!(held(Key::KeypadSubtract, Some('-')), Key::KeypadSubtract);
        for letter in 'a'..='z' {
            let own = Key::ALL.iter().find(|key| format!("{key:?}") == letter.to_uppercase().to_string());
            assert_eq!(held(*own.unwrap(), Some(letter)), *own.unwrap());
        }
    }
    #[test]
    fn wheel_phase_and_logical_pixels() {
        let mut i = InputState::default();
        let wheel = |delta| WindowEvent::MouseWheel {
            device_id: DeviceId::dummy(),
            delta,
            phase: TouchPhase::Moved,
        };
        route_input(&wheel(MouseScrollDelta::LineDelta(0., 1.)), 2., &mut i, 0.);
        assert!(!i.scroll_gesture().fingers_on());
        route_input(
            &wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(10., 8.))),
            2.,
            &mut i,
            1.,
        );
        assert!(i.scroll_gesture().fingers_on());
        assert!(matches!(&i.events()[1].event,Input::Scroll(s) if s.delta==Vec2::new(5.,4.)));
        route_input(&WindowEvent::Focused(false), 2., &mut i, 2.);
        assert!(!i.scroll_gesture().fingers_on());
    }
    #[test]
    fn focus_cancels_contacts_modifiers_and_ime() {
        let mut i = InputState::default();
        let touch = Touch {
            device_id: DeviceId::dummy(),
            phase: TouchPhase::Started,
            location: PhysicalPosition::new(18., 12.),
            force: Some(Force::Normalized(0.7)),
            id: 42,
        };
        route_input(&WindowEvent::Touch(touch), 1.5, &mut i, 0.);
        assert_eq!(i.contacts().next().unwrap().position, Vec2::new(12., 8.));
        i.push(Input::key(Key::ControlLeft, true));
        route_input(
            &WindowEvent::Ime(Ime::Preedit("abc".into(), Some((1, 2)))),
            1.,
            &mut i,
            1.,
        );
        assert!(i.composition.is_some());
        route_input(&WindowEvent::Focused(false), 1., &mut i, 2.);
        assert!(i.composition.is_none() && !i.modifiers.control && i.contacts().next().is_none());
        assert!(i.released(Key::ControlLeft));
    }
}

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputEventKind {
    KeyDown,
    KeyUp,
    Text,
    Composition,
    PointerDown,
    PointerUp,
    PointerMove,
    PointerCancel,
    Scroll,
}

impl InputEventKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::KeyDown => "KeyDown",
            Self::KeyUp => "KeyUp",
            Self::Text => "Text",
            Self::Composition => "Composition",
            Self::PointerDown => "PointerDown",
            Self::PointerUp => "PointerUp",
            Self::PointerMove => "PointerMove",
            Self::PointerCancel => "PointerCancel",
            Self::Scroll => "Scroll",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value.trim().to_ascii_lowercase().as_str() {
            "keydown" => Self::KeyDown,
            "keyup" => Self::KeyUp,
            "text" => Self::Text,
            "composition" => Self::Composition,
            "pointerdown" => Self::PointerDown,
            "pointerup" => Self::PointerUp,
            "pointermove" => Self::PointerMove,
            "pointercancel" => Self::PointerCancel,
            "scroll" => Self::Scroll,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PointerKind {
    #[default]
    Mouse,
    Touch,
    Pen,
    Unknown,
}

impl PointerKind {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Mouse => "Mouse",
            Self::Touch => "Touch",
            Self::Pen => "Pen",
            Self::Unknown => "Unknown",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "mouse" => Self::Mouse,
            "touch" => Self::Touch,
            "pen" => Self::Pen,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
    X1,
    X2,
    Unknown,
}

impl MouseButton {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Middle => "Middle",
            Self::X1 => "X1",
            Self::X2 => "X2",
            Self::Unknown => "Unknown",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "left" => Self::Left,
            "right" => Self::Right,
            "middle" => Self::Middle,
            "x1" => Self::X1,
            "x2" => Self::X2,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScrollPhase {
    #[default]
    None,
    Begin,
    Update,
    End,
}

impl ScrollPhase {
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Begin => "Create",
            Self::Update => "Update",
            Self::End => "End",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "begin" => Self::Begin,
            "update" => Self::Update,
            "end" => Self::End,
            _ => Self::None,
        }
    }
}

pub type KeyModifiers = u32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputEvent {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_modifier_snapshot: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composition_cursor: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub composition_length: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer_id: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_y: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_precise: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_by_page: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scroll_phase: Option<String>,
}

impl InputEvent {
    /// A key press. A non-zero `modifiers` mask is what the host says is held, so it travels with
    /// `hasModifierSnapshot` and the receiver takes it as it is (`InputManager.Events.cs` 161).
    /// Without a mask the receiver works the modifiers out from the keys it has seen held.
    pub fn key_down(key: impl Into<String>, modifiers: u32) -> Self {
        Self {
            kind: InputEventKind::KeyDown.wire_name().to_owned(),
            key: Some(key.into()),
            modifiers: (modifiers != 0).then_some(modifiers),
            has_modifier_snapshot: (modifiers != 0).then_some(true),
            ..Self::empty(InputEventKind::KeyDown)
        }
    }
    /// A key release, with the modifiers as in [`InputEvent::key_down`].
    pub fn key_up(key: impl Into<String>, modifiers: u32) -> Self {
        Self {
            kind: InputEventKind::KeyUp.wire_name().to_owned(),
            key: Some(key.into()),
            modifiers: (modifiers != 0).then_some(modifiers),
            has_modifier_snapshot: (modifiers != 0).then_some(true),
            ..Self::empty(InputEventKind::KeyUp)
        }
    }
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Self::empty(InputEventKind::Text)
        }
    }
    pub fn pointer_move(pointer_kind: PointerKind, pointer_id: i32, x: f32, y: f32) -> Self {
        Self {
            pointer_kind: Some(pointer_kind.wire_name().to_owned()),
            pointer_id: (pointer_id != 0).then_some(pointer_id),
            x: Some(x),
            y: Some(y),
            ..Self::empty(InputEventKind::PointerMove)
        }
    }
    pub fn pointer_down(
        pointer_kind: PointerKind,
        pointer_id: i32,
        x: f32,
        y: f32,
        button: MouseButton,
    ) -> Self {
        Self {
            pointer_kind: Some(pointer_kind.wire_name().to_owned()),
            pointer_id: (pointer_id != 0).then_some(pointer_id),
            x: Some(x),
            y: Some(y),
            button: Some(button.wire_name().to_owned()),
            ..Self::empty(InputEventKind::PointerDown)
        }
    }
    pub fn pointer_up(
        pointer_kind: PointerKind,
        pointer_id: i32,
        x: f32,
        y: f32,
        button: MouseButton,
    ) -> Self {
        Self {
            pointer_kind: Some(pointer_kind.wire_name().to_owned()),
            pointer_id: (pointer_id != 0).then_some(pointer_id),
            x: Some(x),
            y: Some(y),
            button: Some(button.wire_name().to_owned()),
            ..Self::empty(InputEventKind::PointerUp)
        }
    }
    pub fn scroll(scroll_x: f32, scroll_y: f32) -> Self {
        Self {
            scroll_x: Some(scroll_x),
            scroll_y: Some(scroll_y),
            ..Self::empty(InputEventKind::Scroll)
        }
    }

    fn empty(kind: InputEventKind) -> Self {
        Self {
            kind: kind.wire_name().to_owned(),
            timestamp: None,
            key: None,
            modifiers: None,
            has_modifier_snapshot: None,
            text: None,
            composition_cursor: None,
            composition_length: None,
            pointer_kind: None,
            pointer_id: None,
            x: None,
            y: None,
            button: None,
            scroll_x: None,
            scroll_y: None,
            scroll_precise: None,
            scroll_by_page: None,
            scroll_phase: None,
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let kind_str = obj.get("kind").and_then(Value::as_str)?;
        // Accept known kinds; keep unknown as-is for forward compat.
        let kind = InputEventKind::parse(kind_str)
            .map(|k| k.wire_name().to_owned())
            .unwrap_or_else(|| kind_str.to_owned());
        Some(Self {
            kind,
            timestamp: obj.get("timestamp").and_then(Value::as_i64),
            key: obj.get("key").and_then(value_to_string),
            modifiers: obj
                .get("modifiers")
                .and_then(Value::as_u64)
                .map(|v| v as u32),
            has_modifier_snapshot: obj.get("hasModifierSnapshot").and_then(Value::as_bool),
            text: obj.get("text").and_then(Value::as_str).map(str::to_owned),
            composition_cursor: obj
                .get("compositionCursor")
                .and_then(Value::as_i64)
                .map(|v| v as i32),
            composition_length: obj
                .get("compositionLength")
                .and_then(Value::as_i64)
                .map(|v| v as i32),
            pointer_kind: obj
                .get("pointerKind")
                .and_then(Value::as_str)
                .map(str::to_owned),
            pointer_id: obj
                .get("pointerId")
                .and_then(Value::as_i64)
                .map(|v| v as i32),
            x: obj.get("x").and_then(Value::as_f64).map(|v| v as f32),
            y: obj.get("y").and_then(Value::as_f64).map(|v| v as f32),
            button: obj.get("button").and_then(value_to_string),
            scroll_x: obj.get("scrollX").and_then(Value::as_f64).map(|v| v as f32),
            scroll_y: obj.get("scrollY").and_then(Value::as_f64).map(|v| v as f32),
            scroll_precise: obj.get("scrollPrecise").and_then(Value::as_bool),
            scroll_by_page: obj.get("scrollByPage").and_then(Value::as_bool),
            scroll_phase: obj
                .get("scrollPhase")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut o = Map::new();
        o.insert("kind".into(), Value::String(self.kind.clone()));
        if let Some(v) = self.timestamp {
            o.insert("timestamp".into(), v.into());
        }
        if let Some(v) = &self.key {
            o.insert("key".into(), Value::String(v.clone()));
        }
        if let Some(v) = self.modifiers {
            o.insert("modifiers".into(), v.into());
        }
        if let Some(v) = self.has_modifier_snapshot {
            o.insert("hasModifierSnapshot".into(), Value::Bool(v));
        }
        if let Some(v) = &self.text {
            o.insert("text".into(), Value::String(v.clone()));
        }
        if let Some(v) = self.composition_cursor {
            o.insert("compositionCursor".into(), v.into());
        }
        if let Some(v) = self.composition_length {
            o.insert("compositionLength".into(), v.into());
        }
        if let Some(v) = &self.pointer_kind {
            o.insert("pointerKind".into(), Value::String(v.clone()));
        }
        if let Some(v) = self.pointer_id {
            o.insert("pointerId".into(), v.into());
        }
        if let Some(v) = self.x {
            o.insert("x".into(), serde_json::json!(v));
        }
        if let Some(v) = self.y {
            o.insert("y".into(), serde_json::json!(v));
        }
        if let Some(v) = &self.button {
            o.insert("button".into(), Value::String(v.clone()));
        }
        if let Some(v) = self.scroll_x {
            o.insert("scrollX".into(), serde_json::json!(v));
        }
        if let Some(v) = self.scroll_y {
            o.insert("scrollY".into(), serde_json::json!(v));
        }
        if let Some(v) = self.scroll_precise {
            o.insert("scrollPrecise".into(), Value::Bool(v));
        }
        if let Some(v) = self.scroll_by_page {
            o.insert("scrollByPage".into(), Value::Bool(v));
        }
        if let Some(v) = &self.scroll_phase {
            o.insert("scrollPhase".into(), Value::String(v.clone()));
        }
        Value::Object(o)
    }

    pub fn kind(&self) -> Option<InputEventKind> {
        InputEventKind::parse(&self.kind)
    }
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputBatch {
    pub events: Vec<InputEvent>,
}
impl InputEvent {
    /// Convert a Horizon input event into a bridge wire event.
    pub fn from_horizon(event: &horizon_input::Event) -> Option<Self> {
        let timestamp = Some((event.time * 1_000_000.0) as i64);
        let mut out = match &event.event {
            horizon_input::InputEvent::Key { key, down, .. } => {
                let kind = if *down {
                    InputEventKind::KeyDown
                } else {
                    InputEventKind::KeyUp
                };
                let mut ev = Self::empty(kind);
                ev.key = Some(key.name().to_owned());
                ev
            }
            horizon_input::InputEvent::Text(text) => Self::text(text.clone()),
            horizon_input::InputEvent::Composition { text, cursor } => {
                let mut ev = Self::empty(InputEventKind::Composition);
                ev.text = Some(text.clone());
                if let Some(range) = cursor {
                    ev.composition_cursor = Some(range.start as i32);
                    ev.composition_length = Some(range.len() as i32);
                }
                ev
            }
            horizon_input::InputEvent::Pointer(p) => {
                let kind = match p.phase {
                    horizon_input::Phase::Down => InputEventKind::PointerDown,
                    horizon_input::Phase::Up => InputEventKind::PointerUp,
                    horizon_input::Phase::Move => InputEventKind::PointerMove,
                    horizon_input::Phase::Cancel => InputEventKind::PointerCancel,
                };
                let mut ev = Self::empty(kind);
                ev.pointer_kind = Some(
                    match p.kind {
                        horizon_input::PointerKind::Mouse => PointerKind::Mouse,
                        horizon_input::PointerKind::Touch => PointerKind::Touch,
                        horizon_input::PointerKind::Pen => PointerKind::Pen,
                    }
                    .wire_name()
                    .to_owned(),
                );
                if p.id != 0 {
                    ev.pointer_id = Some(p.id as i32);
                }
                ev.x = Some(p.position.x);
                ev.y = Some(p.position.y);
                if matches!(
                    p.phase,
                    horizon_input::Phase::Down | horizon_input::Phase::Up
                ) {
                    ev.button = Some(mouse_button_name(p.button).to_owned());
                }
                ev
            }
            horizon_input::InputEvent::Scroll(s) => {
                let mut ev = Self::scroll(s.delta.x, s.delta.y);
                ev.scroll_precise = Some(matches!(s.unit, horizon_input::ScrollUnit::Pixels));
                ev.scroll_by_page = Some(matches!(s.unit, horizon_input::ScrollUnit::Pages));
                ev.scroll_phase = Some(
                    match s.phase {
                        horizon_input::ScrollPhase::None => ScrollPhase::None,
                        horizon_input::ScrollPhase::Touching
                        | horizon_input::ScrollPhase::MayBegin => ScrollPhase::Begin,
                        horizon_input::ScrollPhase::Released
                        | horizon_input::ScrollPhase::Momentum => ScrollPhase::Update,
                        horizon_input::ScrollPhase::MomentumEnded => ScrollPhase::End,
                    }
                    .wire_name()
                    .to_owned(),
                );
                ev
            }
            horizon_input::InputEvent::Focus(focused) => {
                // Focus is represented as a dedicated wire message in C#; keep as a synthetic event only when needed.
                // Callers should prefer BridgeMessage::Focus.
                let mut ev = Self::empty(InputEventKind::PointerCancel);
                ev.kind = "Focus".to_owned();
                ev.text = None;
                ev.pointer_kind = None;
                ev.x = None;
                ev.y = None;
                // Encode focus in button field is wrong; use timestamp only and let caller emit Focus message.
                let _ = focused;
                return None;
            }
            // Modifiers/paste/gamepad/magnify/etc have no direct C# bridge input-event shape.
            _ => return None,
        };
        out.timestamp = timestamp;
        out.modifiers = Some(modifiers_to_bits(event.modifiers));
        if out.modifiers == Some(0) {
            out.modifiers = None;
        }
        // A Horizon event carries the modifiers as they were when it happened, even none at all, so a
        // key event is a snapshot the receiver must not replace with its own count of held keys.
        if matches!(event.event, horizon_input::InputEvent::Key { .. }) {
            out.has_modifier_snapshot = Some(true);
        }
        Some(out)
    }

    /// Convert a bridge wire event into a Horizon input event.
    /// Returns `(time_seconds, event, modifiers, mouse_pos_hint)`.
    pub fn to_horizon(&self) -> Option<horizon_input::Event> {
        let kind = self.kind()?;
        let time = self.timestamp.unwrap_or(0) as f64 / 1_000_000.0;
        let modifiers = bits_to_modifiers(self.modifiers.unwrap_or(0));
        let mouse = glam::Vec2::new(self.x.unwrap_or(0.0), self.y.unwrap_or(0.0));
        let event = match kind {
            InputEventKind::KeyDown | InputEventKind::KeyUp => {
                let key = horizon_input::Key::parse(self.key.as_deref()?)?;
                horizon_input::InputEvent::Key {
                    key,
                    down: kind == InputEventKind::KeyDown,
                    repeat: false,
                }
            }
            InputEventKind::Text => {
                horizon_input::InputEvent::Text(self.text.clone().unwrap_or_default())
            }
            InputEventKind::Composition => horizon_input::InputEvent::Composition {
                text: self.text.clone().unwrap_or_default(),
                cursor: match (self.composition_cursor, self.composition_length) {
                    (Some(start), Some(len)) if start >= 0 && len >= 0 => {
                        let s = start as usize;
                        Some(s..s + len as usize)
                    }
                    _ => None,
                },
            },
            InputEventKind::PointerDown
            | InputEventKind::PointerUp
            | InputEventKind::PointerMove
            | InputEventKind::PointerCancel => {
                let phase = match kind {
                    InputEventKind::PointerDown => horizon_input::Phase::Down,
                    InputEventKind::PointerUp => horizon_input::Phase::Up,
                    InputEventKind::PointerMove => horizon_input::Phase::Move,
                    InputEventKind::PointerCancel => horizon_input::Phase::Cancel,
                    _ => return None,
                };
                let pointer_kind = match self
                    .pointer_kind
                    .as_deref()
                    .map(PointerKind::parse)
                    .unwrap_or_default()
                {
                    PointerKind::Mouse => horizon_input::PointerKind::Mouse,
                    PointerKind::Touch => horizon_input::PointerKind::Touch,
                    PointerKind::Pen => horizon_input::PointerKind::Pen,
                    PointerKind::Unknown => horizon_input::PointerKind::Mouse,
                };
                let button = parse_mouse_button(self.button.as_deref().unwrap_or("Left"));
                horizon_input::InputEvent::Pointer(horizon_input::Pointer {
                    id: self.pointer_id.unwrap_or(0) as u64,
                    kind: pointer_kind,
                    phase,
                    position: glam::Vec2::new(self.x.unwrap_or(0.0), self.y.unwrap_or(0.0)),
                    button,
                    pressure: 0.0,
                    tilt: glam::Vec2::ZERO,
                    eraser: false,
                })
            }
            InputEventKind::Scroll => horizon_input::InputEvent::Scroll(horizon_input::Scroll {
                delta: glam::Vec2::new(self.scroll_x.unwrap_or(0.0), self.scroll_y.unwrap_or(0.0)),
                unit: if self.scroll_by_page.unwrap_or(false) {
                    horizon_input::ScrollUnit::Pages
                } else if self.scroll_precise.unwrap_or(false) {
                    horizon_input::ScrollUnit::Pixels
                } else {
                    horizon_input::ScrollUnit::Lines
                },
                phase: match self
                    .scroll_phase
                    .as_deref()
                    .map(ScrollPhase::parse)
                    .unwrap_or_default()
                {
                    ScrollPhase::None => horizon_input::ScrollPhase::None,
                    ScrollPhase::Begin => horizon_input::ScrollPhase::Touching,
                    ScrollPhase::Update => horizon_input::ScrollPhase::Released,
                    ScrollPhase::End => horizon_input::ScrollPhase::MomentumEnded,
                },
            }),
        };
        Some(horizon_input::Event {
            time,
            event,
            modifiers,
            mouse,
        })
    }
}

fn mouse_button_name(button: horizon_input::MouseButton) -> &'static str {
    match button {
        horizon_input::MouseButton::Left => "Left",
        horizon_input::MouseButton::Right => "Right",
        horizon_input::MouseButton::Middle => "Middle",
        horizon_input::MouseButton::Button4 => "X1",
        horizon_input::MouseButton::Button5 => "X2",
        _ => "Unknown",
    }
}

fn parse_mouse_button(name: &str) -> horizon_input::MouseButton {
    match name.trim().to_ascii_lowercase().as_str() {
        "left" => horizon_input::MouseButton::Left,
        "right" => horizon_input::MouseButton::Right,
        "middle" => horizon_input::MouseButton::Middle,
        "x1" | "button4" => horizon_input::MouseButton::Button4,
        "x2" | "button5" => horizon_input::MouseButton::Button5,
        "button6" => horizon_input::MouseButton::Button6,
        "button7" => horizon_input::MouseButton::Button7,
        "button8" => horizon_input::MouseButton::Button8,
        "button9" => horizon_input::MouseButton::Button9,
        "button10" => horizon_input::MouseButton::Button10,
        "button11" => horizon_input::MouseButton::Button11,
        "button12" => horizon_input::MouseButton::Button12,
        _ => horizon_input::MouseButton::Unknown,
    }
}

fn modifiers_to_bits(m: horizon_input::Modifiers) -> u32 {
    (m.shift as u32)
        | ((m.control as u32) << 1)
        | ((m.alt as u32) << 2)
        | ((m.super_key as u32) << 3)
}
fn bits_to_modifiers(bits: u32) -> horizon_input::Modifiers {
    horizon_input::Modifiers {
        shift: bits & 1 != 0,
        control: bits & 2 != 0,
        alt: bits & 4 != 0,
        super_key: bits & 8 != 0,
    }
}

/// Apply bridge wire input events to a Horizon `InputState`.
pub fn apply_bridge_events_to_input_state(
    state: &mut horizon_input::InputState,
    events: &[InputEvent],
) {
    for ev in events {
        if let Some(h) = ev.to_horizon() {
            // A key event that says which modifiers are held is taken at its word, as the C# input
            // manager does, so a modifier held before the editor attached still counts. Without the
            // snapshot the state's own count of held keys stands.
            if ev.has_modifier_snapshot == Some(true)
                && matches!(h.event, horizon_input::InputEvent::Key { .. })
                && h.modifiers != state.modifiers
            {
                state.push_at(h.time, horizon_input::InputEvent::Modifiers(h.modifiers));
            }
            state.push_at(h.time, h.event);
        }
    }
}

/// Convert horizon input events to bridge wire events, dropping unsupported ones.
pub fn horizon_events_to_bridge(events: &[horizon_input::Event]) -> Vec<InputEvent> {
    events.iter().filter_map(InputEvent::from_horizon).collect()
}

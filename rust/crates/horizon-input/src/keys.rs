//! Stable identifiers for platform input, replay and user bindings.
macro_rules! keys {
    ($($key:ident = $code:literal),* $(,)?) => {
        #[repr(i32)]
        #[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
        pub enum Key { #[default] Unknown=-1, $($key=$code,)* }
        impl Key {
            pub const ALL: &'static [Self] = &[$(Self::$key,)*];
            pub const D0: Self = Self::Number0;
            pub const fn value(self)->i32{self as i32}
            pub const fn index(self)->Option<usize>{
                if self.value()<0 {None} else{Some(self as usize)}
            }
            pub const fn from_value(value:i32)->Self{
                match value { $($code=>Self::$key,)* _=>Self::Unknown }
            }
            pub const fn name(self)->&'static str{
                match self {$(Self::$key=>stringify!($key),)* Self::Unknown=>"Unknown"}
            }
            pub fn parse(name:&str)->Option<Self>{
                let name=name.trim();
                if name.eq_ignore_ascii_case("D0"){return Some(Self::Number0)}
                Self::ALL.iter().copied().find(|k| k.name().eq_ignore_ascii_case(name))
            }
            pub const fn is_modifier(self)->bool{
                matches!(self, Self::ShiftLeft|Self::ShiftRight|Self::ControlLeft|Self::ControlRight|
                Self::AltLeft|Self::AltRight|Self::SuperLeft|Self::SuperRight)
            }
        }
    }
}

keys! {
    Space = 32,
    Apostrophe = 39,
    Comma = 44,
    Minus = 45,
    Period = 46,
    Slash = 47,
    Number0 = 48,
    Number1 = 49,
    Number2 = 50,
    Number3 = 51,
    Number4 = 52,
    Number5 = 53,
    Number6 = 54,
    Number7 = 55,
    Number8 = 56,
    Number9 = 57,
    Semicolon = 59,
    Equal = 61,
    A = 65,
    B = 66,
    C = 67,
    D = 68,
    E = 69,
    F = 70,
    G = 71,
    H = 72,
    I = 73,
    J = 74,
    K = 75,
    L = 76,
    M = 77,
    N = 78,
    O = 79,
    P = 80,
    Q = 81,
    R = 82,
    S = 83,
    T = 84,
    U = 85,
    V = 86,
    W = 87,
    X = 88,
    Y = 89,
    Z = 90,
    LeftBracket = 91,
    BackSlash = 92,
    RightBracket = 93,
    GraveAccent = 96,
    World1 = 161,
    World2 = 162,
    Escape = 256,
    Enter = 257,
    Tab = 258,
    Backspace = 259,
    Insert = 260,
    Delete = 261,
    Right = 262,
    Left = 263,
    Down = 264,
    Up = 265,
    PageUp = 266,
    PageDown = 267,
    Home = 268,
    End = 269,
    CapsLock = 280,
    ScrollLock = 281,
    NumLock = 282,
    PrintScreen = 283,
    Pause = 284,
    F1 = 290,
    F2 = 291,
    F3 = 292,
    F4 = 293,
    F5 = 294,
    F6 = 295,
    F7 = 296,
    F8 = 297,
    F9 = 298,
    F10 = 299,
    F11 = 300,
    F12 = 301,
    F13 = 302,
    F14 = 303,
    F15 = 304,
    F16 = 305,
    F17 = 306,
    F18 = 307,
    F19 = 308,
    F20 = 309,
    F21 = 310,
    F22 = 311,
    F23 = 312,
    F24 = 313,
    F25 = 314,
    Keypad0 = 320,
    Keypad1 = 321,
    Keypad2 = 322,
    Keypad3 = 323,
    Keypad4 = 324,
    Keypad5 = 325,
    Keypad6 = 326,
    Keypad7 = 327,
    Keypad8 = 328,
    Keypad9 = 329,
    KeypadDecimal = 330,
    KeypadDivide = 331,
    KeypadMultiply = 332,
    KeypadSubtract = 333,
    KeypadAdd = 334,
    KeypadEnter = 335,
    KeypadEqual = 336,
    ShiftLeft = 340,
    ControlLeft = 341,
    AltLeft = 342,
    SuperLeft = 343,
    ShiftRight = 344,
    ControlRight = 345,
    AltRight = 346,
    SuperRight = 347,
    Menu = 348
}

/// A button on a mouse or other pointing device.
#[repr(i32)]
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum MouseButton {
    #[default]
    Unknown = -1,
    Left = 0,
    Right = 1,
    Middle = 2,
    Button4 = 3,
    Button5 = 4,
    Button6 = 5,
    Button7 = 6,
    Button8 = 7,
    Button9 = 8,
    Button10 = 9,
    Button11 = 10,
    Button12 = 11,
}

impl MouseButton {
    /// The stable numeric value, `-1` for [`MouseButton::Unknown`].
    pub const fn value(self) -> i32 {
        self as i32
    }

    /// The index into a fixed-size button table, or `None` for an unknown button.
    pub const fn index(self) -> Option<usize> {
        let value = self as i32;
        if value >= 0 && value < super::MOUSE_BUTTON_SLOTS as i32 {
            Some(value as usize)
        } else {
            None
        }
    }

    /// Rebuilds a button from a platform value.
    pub const fn from_value(value: i32) -> Self {
        match value {
            0 => Self::Left,
            1 => Self::Right,
            2 => Self::Middle,
            3 => Self::Button4,
            4 => Self::Button5,
            5 => Self::Button6,
            6 => Self::Button7,
            7 => Self::Button8,
            8 => Self::Button9,
            9 => Self::Button10,
            10 => Self::Button11,
            11 => Self::Button12,
            _ => Self::Unknown,
        }
    }

    /// The bit for this button in a live-button mask.
    pub const fn bit(self) -> u32 {
        match self.index() {
            Some(index) => 1u32 << index,
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_values_and_aliases_are_stable() {
        assert_eq!(Key::Unknown.value(), -1);
        assert_eq!(Key::Space.value(), 32);
        assert_eq!(Key::A.value(), 65);
        assert_eq!(Key::Number0.value(), Key::D0.value());
        assert_eq!(Key::Number9.value(), 57);
        assert_eq!(Key::Escape.value(), 256);
        assert_eq!(Key::ShiftLeft.value(), 340);
        assert_eq!(Key::Menu.value(), 348);
    }

    #[test]
    fn keys_roundtrip_through_their_values_and_names() {
        for value in Key::ALL.iter().map(|key| key.value()) {
            let key = Key::from_value(value);
            assert_ne!(key, Key::Unknown, "value {value} must be a declared key");
            assert_eq!(key.value(), value);
            assert_eq!(Key::parse(key.name()), Some(key));
        }
        assert_eq!(Key::from_value(33), Key::Unknown);
        assert_eq!(Key::from_value(-1), Key::Unknown);
        assert_eq!(Key::from_value(9999), Key::Unknown);
        assert_eq!(Key::parse("ctrl"), None);
    }

    #[test]
    fn mouse_button_values_and_bits() {
        assert_eq!(MouseButton::Unknown.value(), -1);
        assert_eq!(MouseButton::Left.value(), 0);
        assert_eq!(MouseButton::Left.bit(), 1);
        assert_eq!(MouseButton::Middle.bit(), 4);
        assert_eq!(MouseButton::Button12.bit(), 1 << 11);
        assert_eq!(MouseButton::from_value(2), MouseButton::Middle);
        assert_eq!(MouseButton::from_value(12), MouseButton::Unknown);
        assert_eq!(MouseButton::Unknown.index(), None);
    }
}

//! Values the inspector reads and writes, and the numbers they are made of.
//!
//! The C# `Inspectable` boxes whatever reflection finds. Rust has no reflection, so a
//! value is one of a few explicit shapes ([`Value`]) and a type says how it maps to them
//! ([`InspectValue`]).

use glam::{Vec2, Vec3, Vec4};
use horizon_core::Color;

/// The kind of number a field holds, so what is typed into the inspector can be kept
/// inside of what the field can hold: a `u8` doesn't go to 300 and nothing unsigned goes
/// under zero (`Inspectable.ToNumber`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberKind {
    F32,
    F64,
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
}

/// A number out of a field, whole numbers stay whole at any size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Number {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl Number {
    /// The number as a float, for a slider or a text box.
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Int(v) => v as f64,
            Self::UInt(v) => v as f64,
            Self::Float(v) => v,
        }
    }
}

impl NumberKind {
    /// The name of the Rust type, which is what a Rust programmer calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
        }
    }

    /// Whether the kind holds only whole numbers (`Inspectable.IsWhole`).
    pub fn is_whole(self) -> bool {
        !matches!(self, Self::F32 | Self::F64)
    }

    /// A number typed or dragged to the kind the field wants, rounded to the nearest whole
    /// number (halves to the even one, as `Math.Round` does) and clamped for the whole kinds.
    pub fn convert(self, value: f64) -> Number {
        if !self.is_whole() {
            return Number::Float(if self == Self::F32 {
                f64::from(value as f32)
            } else {
                value
            });
        }
        let whole = if value.is_nan() {
            0.0
        } else {
            value.round_ties_even()
        };
        // `as` saturates for floats, which is the clamp wanted for the 64 bit kinds
        match self {
            Self::I8 => Number::Int(whole.clamp(f64::from(i8::MIN), f64::from(i8::MAX)) as i64),
            Self::I16 => Number::Int(whole.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i64),
            Self::I32 => Number::Int(whole.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64),
            Self::I64 | Self::Isize => Number::Int(whole as i64),
            Self::U8 => Number::UInt(whole.clamp(0.0, f64::from(u8::MAX)) as u64),
            Self::U16 => Number::UInt(whole.clamp(0.0, f64::from(u16::MAX)) as u64),
            Self::U32 => Number::UInt(whole.clamp(0.0, f64::from(u32::MAX)) as u64),
            Self::U64 | Self::Usize => Number::UInt(whole.max(0.0) as u64),
            Self::F32 | Self::F64 => unreachable!("handled above"),
        }
    }

    /// A number already of some kind, brought to this one without a trip through a float
    /// where it would lose digits.
    pub fn convert_number(self, number: Number) -> Number {
        match (self, number) {
            (Self::I64 | Self::Isize, Number::Int(v)) => Number::Int(v),
            (Self::U64 | Self::Usize, Number::UInt(v)) => Number::UInt(v),
            (Self::I64 | Self::Isize, Number::UInt(v)) => {
                Number::Int(i64::try_from(v).unwrap_or(i64::MAX))
            }
            (Self::U64 | Self::Usize, Number::Int(v)) => {
                Number::UInt(u64::try_from(v).unwrap_or(0))
            }
            _ => self.convert(number.as_f64()),
        }
    }
}

/// What a row of the inspector holds, and so which editor it gets.
#[derive(Clone, Debug, PartialEq)]
pub enum ValueKind {
    Bool,
    Number(NumberKind),
    Text,
    Vec2,
    Vec3,
    Vec4,
    /// A colour, four numbers from 0 to 1 that get a swatch (`Color`).
    Color,
    /// One of a few, picked from a list.
    Choice(Vec<String>),
    /// Something with an inside of its own that opens up into the same thing one level down.
    Inside,
}

/// A value the inspector shows or writes.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Nothing, an `Option` that is `None`.
    Null,
    Bool(bool),
    Number(Number),
    Text(String),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    /// A colour as straight-alpha floats.
    Color(Color),
    /// The position of the picked one in a [`ValueKind::Choice`].
    Choice(usize),
    /// Something that opens, with what it is and how many things are inside of it.
    Inside {
        type_name: String,
        count: usize,
    },
}

impl Value {
    /// The value as one line of text, for a row that cannot be edited.
    pub fn describe(&self, kind: &ValueKind) -> String {
        match self {
            Self::Null => "none".to_owned(),
            Self::Bool(v) => v.to_string(),
            Self::Number(Number::Int(v)) => v.to_string(),
            Self::Number(Number::UInt(v)) => v.to_string(),
            Self::Number(Number::Float(v)) => format!("{v}"),
            Self::Text(v) => v.clone(),
            Self::Vec2(v) => format!("({}, {})", v.x, v.y),
            Self::Vec3(v) => format!("({}, {}, {})", v.x, v.y, v.z),
            Self::Vec4(v) => format!("({}, {}, {}, {})", v.x, v.y, v.z, v.w),
            Self::Color(c) => format!("({}, {}, {}, {})", c.r, c.g, c.b, c.a),
            Self::Choice(i) => match kind {
                ValueKind::Choice(names) => names.get(*i).cloned().unwrap_or_else(|| i.to_string()),
                _ => i.to_string(),
            },
            Self::Inside { type_name, count } => format!("{type_name} ({count})"),
        }
    }
}

/// A type the inspector can show a row for, and write one back into.
pub trait InspectValue: Sized {
    /// The editor the row gets.
    fn kind() -> ValueKind;
    /// What a type of this kind is called (`Inspectable.NameOf`).
    fn type_name() -> String;
    fn to_value(&self) -> Value;
    /// The value written back, or what was wrong with it.
    fn from_value(value: &Value) -> Result<Self, String>;
}

fn wrong<T: InspectValue>(value: &Value) -> String {
    format!("{} can't be set to {value:?}", T::type_name())
}

macro_rules! numbers {
    ($($ty:ty => $kind:ident, $variant:ident, $wide:ty);* $(;)?) => {$(
        impl InspectValue for $ty {
            fn kind() -> ValueKind { ValueKind::Number(NumberKind::$kind) }
            fn type_name() -> String { NumberKind::$kind.name().to_owned() }
            fn to_value(&self) -> Value { Value::Number(Number::$variant(*self as $wide)) }
            fn from_value(value: &Value) -> Result<Self, String> {
                match value {
                    Value::Number(n) => match NumberKind::$kind.convert_number(*n) {
                        Number::Int(v) => Ok(v as $ty),
                        Number::UInt(v) => Ok(v as $ty),
                        Number::Float(v) => Ok(v as $ty),
                    },
                    _ => Err(wrong::<Self>(value)),
                }
            }
        }
    )*};
}

numbers! {
    f32 => F32, Float, f64;
    f64 => F64, Float, f64;
    i8 => I8, Int, i64;
    i16 => I16, Int, i64;
    i32 => I32, Int, i64;
    i64 => I64, Int, i64;
    isize => Isize, Int, i64;
    u8 => U8, UInt, u64;
    u16 => U16, UInt, u64;
    u32 => U32, UInt, u64;
    u64 => U64, UInt, u64;
    usize => Usize, UInt, u64;
}

impl InspectValue for bool {
    fn kind() -> ValueKind {
        ValueKind::Bool
    }
    fn type_name() -> String {
        "bool".to_owned()
    }
    fn to_value(&self) -> Value {
        Value::Bool(*self)
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Bool(v) => Ok(*v),
            _ => Err(wrong::<Self>(value)),
        }
    }
}

impl InspectValue for String {
    fn kind() -> ValueKind {
        ValueKind::Text
    }
    fn type_name() -> String {
        "String".to_owned()
    }
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Text(v) => Ok(v.clone()),
            _ => Err(wrong::<Self>(value)),
        }
    }
}

macro_rules! vectors {
    ($($ty:ty => $kind:ident, $name:literal);* $(;)?) => {$(
        impl InspectValue for $ty {
            fn kind() -> ValueKind { ValueKind::$kind }
            fn type_name() -> String { $name.to_owned() }
            fn to_value(&self) -> Value { Value::$kind(*self) }
            fn from_value(value: &Value) -> Result<Self, String> {
                match value {
                    Value::$kind(v) => Ok(*v),
                    _ => Err(wrong::<Self>(value)),
                }
            }
        }
    )*};
}

vectors! {
    Vec2 => Vec2, "Vec2";
    Vec3 => Vec3, "Vec3";
    Vec4 => Vec4, "Vec4";
}

impl InspectValue for Color {
    fn kind() -> ValueKind {
        ValueKind::Color
    }
    fn type_name() -> String {
        "Color".to_owned()
    }
    fn to_value(&self) -> Value {
        Value::Color(*self)
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Color(v) => Ok(*v),
            Value::Vec4(v) => Ok(Color {
                r: v.x,
                g: v.y,
                b: v.z,
                a: v.w,
            }),
            _ => Err(wrong::<Self>(value)),
        }
    }
}

impl<T: InspectValue> InspectValue for Option<T> {
    fn kind() -> ValueKind {
        T::kind()
    }
    fn type_name() -> String {
        format!("Option<{}>", T::type_name())
    }
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null, T::to_value)
    }
    fn from_value(value: &Value) -> Result<Self, String> {
        match value {
            Value::Null => Ok(None),
            other => T::from_value(other).map(Some),
        }
    }
}

/// Whether three or four numbers by that name are a colour (`Inspectable.IsColour`).
pub fn is_colour(name: &str, hint: &Hint) -> bool {
    let lower = name.to_ascii_lowercase();
    hint.colour
        || lower.contains("color")
        || lower.contains("colour")
        || lower.contains("tint")
        || lower == "ambient"
}

/// What a field says about itself beyond its type (`InspectAttribute`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hint {
    /// The least and the most the number can be dragged to, a slider is shown between the
    /// two. No slider while they are the same.
    pub min: f32,
    pub max: f32,
    /// Whether three or four numbers are a colour and get a picker, for one that isn't called
    /// a colour or a tint.
    pub colour: bool,
}

impl Hint {
    pub fn has_range(&self) -> bool {
        self.max > self.min
    }
}

/// Short Rust name of a type, `Vec<Light2D>` rather than `alloc::vec::Vec<horizon::Light2D>`
/// (`Inspectable.NameOf`).
pub fn short_type_name(full: &str) -> String {
    let mut out = String::with_capacity(full.len());
    let mut segment_start = 0;
    for (i, c) in full.char_indices() {
        if matches!(c, '<' | '>' | ',' | ' ' | '(' | ')' | '[' | ']' | '&' | ';') {
            out.push_str(last_path_segment(&full[segment_start..i]));
            out.push(c);
            segment_start = i + c.len_utf8();
        }
    }
    out.push_str(last_path_segment(&full[segment_start..]));
    out
}

fn last_path_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_inside_what_the_field_holds() {
        assert_eq!(NumberKind::U8.convert(300.0), Number::UInt(255));
        assert_eq!(NumberKind::U32.convert(-4.0), Number::UInt(0));
        assert_eq!(NumberKind::I32.convert(2.6), Number::Int(3));
        assert_eq!(NumberKind::I32.convert(2.5), Number::Int(2));
        assert_eq!(
            NumberKind::F32.convert(2.6),
            Number::Float(f64::from(2.6f32))
        );
        assert_eq!(
            <u8 as InspectValue>::from_value(&Value::Number(Number::Float(999.0))),
            Ok(255)
        );
    }

    #[test]
    fn wide_whole_numbers_keep_their_digits() {
        let big = i64::MAX - 1;
        assert_eq!(
            NumberKind::I64.convert_number(Number::Int(big)),
            Number::Int(big)
        );
        assert_eq!(<i64 as InspectValue>::from_value(&big.to_value()), Ok(big));
    }

    #[test]
    fn colours_are_told_by_their_names_and_types_are_called_what_they_are() {
        let none = Hint::default();
        assert!(is_colour("ClearColor", &none));
        assert!(is_colour("tint", &none));
        assert!(!is_colour("Position", &none));
        assert!(is_colour(
            "Glow",
            &Hint {
                colour: true,
                ..Hint::default()
            }
        ));
        assert_eq!(
            short_type_name("alloc::vec::Vec<horizon::Light2D>"),
            "Vec<Light2D>"
        );
        assert_eq!(short_type_name("core::option::Option<f32>"), "Option<f32>");
        assert_eq!(short_type_name("[i32; 3]"), "[i32; 3]");
    }

    #[test]
    fn an_option_that_is_none_is_null() {
        assert_eq!(None::<f32>.to_value(), Value::Null);
        assert_eq!(<Option<f32>>::from_value(&Value::Null), Ok(None));
        assert_eq!(<Option<f32>>::from_value(&1.5f32.to_value()), Ok(Some(1.5)));
    }
}

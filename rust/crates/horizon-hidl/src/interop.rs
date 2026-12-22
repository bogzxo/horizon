//! Typed data in and out of HIDL: the C# `HIDLSerializer`.
//!
//! C# reads a type's members by reflection (`HidlName`, `HidlComment`, `HidlIgnore` on them). Rust has no reflection
//! and this crate has no proc macro, so a type says its members once, in a declarative macro, and gets the same
//! behavior:
//!
//! ```
//! use horizon_hidl::{FromHidl, ToHidl, hidl_data, hidl_enum};
//!
//! #[derive(Default, Debug, PartialEq)]
//! struct Window {
//!     title: String,
//!     width: u32,
//!     resizable: bool,
//!     scale: Option<f32>,
//!     tags: Vec<String>,
//! }
//! hidl_data!(Window {
//!     title => "What the window is called.",
//!     width,
//!     resizable as "can_resize",
//!     scale,
//!     tags,
//! });
//!
//! let window = Window { title: "Horizon".into(), width: 1280, resizable: true, scale: None, tags: vec![] };
//! let text = window.to_hidl_text("window").unwrap();
//! let read = horizon_hidl::parse(&text).unwrap();
//! assert_eq!(Window::from_hidl(&read), Some(window));
//! ```
//!
//! What it does as C# does: names are `snake_case`; a missing key leaves the field as it was; a key that can't be
//! read as the field's type leaves it too; a list or a map is cleared and filled with what is read; an enum is its
//! snake_case name, read without regard to case. A field left out of the macro is `HidlIgnore`. What differs is
//! recorded in the crate docs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::{
    Value,
    document::{HidlDocument, HidlObject, Item, shortest},
};

/// `WindowSize` and `window_size` are `window_size`, `HTTPServer` is `http_server`, `Vector2D` is `vector2_d`
/// (the same rule as the C# serializer's, a capital after a lowercase letter or a digit starts a word, and so does
/// the last of a run of capitals when a lowercase letter follows).
pub fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut text = String::with_capacity(name.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let word_starts = i > 0
                && (chars[i - 1].is_lowercase()
                    || chars[i - 1].is_ascii_digit()
                    || (i + 1 < chars.len()
                        && chars[i + 1].is_lowercase()
                        && chars[i - 1].is_uppercase()));
            if word_starts && !text.is_empty() && !text.ends_with('_') {
                text.push('_');
            }
            text.extend(c.to_lowercase());
        } else {
            text.push(c);
        }
    }
    text
}

/// Something written as HIDL.
pub trait ToHidl {
    /// What it comes to, with comments where there are any. `None` where it has nothing to write (what C#'s
    /// serializer leaves out as null).
    fn to_item(&self) -> Option<Item>;

    /// The plain value.
    fn to_hidl(&self) -> Option<Value> {
        self.to_item().map(|item| item.to_value())
    }

    /// `let name = value;` as a file's text, comments over the keys, `None` when there is nothing to write or
    /// `name` isn't a name a variable can have.
    fn to_hidl_text(&self, name: &str) -> Option<String> {
        HidlDocument::new()
            .declare(name, self.to_item()?, None)
            .write()
            .ok()
    }
}

/// Something read from HIDL.
pub trait FromHidl: Sized {
    /// What a value reads as, `None` when it isn't one.
    fn from_hidl(value: &Value) -> Option<Self>;

    /// Reads into what is there, so what the value doesn't say stays as it was. `false` when the value isn't one.
    fn populate(&mut self, value: &Value) -> bool {
        match Self::from_hidl(value) {
            Some(read) => {
                *self = read;
                true
            }
            None => false,
        }
    }
}

impl ToHidl for Value {
    fn to_item(&self) -> Option<Item> {
        match self {
            Value::Function(_) => None,
            other => Some(Item::Value(other.clone())),
        }
    }
}
impl FromHidl for Value {
    fn from_hidl(value: &Value) -> Option<Self> {
        Some(value.clone())
    }
}

impl ToHidl for bool {
    fn to_item(&self) -> Option<Item> {
        Some(Item::Value(Value::Bool(*self)))
    }
}
impl FromHidl for bool {
    fn from_hidl(value: &Value) -> Option<Self> {
        match value {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

impl ToHidl for String {
    fn to_item(&self) -> Option<Item> {
        Some(Item::Value(Value::String(self.clone())))
    }
}
impl FromHidl for String {
    fn from_hidl(value: &Value) -> Option<Self> {
        match value {
            Value::String(s) => Some(s.clone()),
            _ => None,
        }
    }
}
impl ToHidl for str {
    fn to_item(&self) -> Option<Item> {
        Some(Item::Value(Value::String(self.to_string())))
    }
}

impl ToHidl for f32 {
    fn to_item(&self) -> Option<Item> {
        self.is_finite()
            .then(|| Item::Value(Value::Number(shortest(*self))))
    }
}
impl FromHidl for f32 {
    fn from_hidl(value: &Value) -> Option<Self> {
        match value {
            Value::Number(n) => Some(*n as f32),
            _ => None,
        }
    }
}
impl ToHidl for f64 {
    fn to_item(&self) -> Option<Item> {
        self.is_finite().then(|| Item::Value(Value::Number(*self)))
    }
}
impl FromHidl for f64 {
    fn from_hidl(value: &Value) -> Option<Self> {
        match value {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
}

macro_rules! integers {
    ($($ty:ty),*) => {$(
        impl ToHidl for $ty {
            fn to_item(&self) -> Option<Item> {
                Some(Item::Value(Value::Number(*self as f64)))
            }
        }
        impl FromHidl for $ty {
            /// A number rounded to the nearest whole one, `None` when it doesn't fit.
            fn from_hidl(value: &Value) -> Option<Self> {
                match value {
                    Value::Number(n) if n.is_finite() => {
                        let n = n.round();
                        (n >= <$ty>::MIN as f64 && n <= <$ty>::MAX as f64).then_some(n as $ty)
                    }
                    _ => None,
                }
            }
        }
    )*};
}
integers!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

macro_rules! vectors {
    ($($n:literal),*) => {$(
        impl ToHidl for [f32; $n] {
            fn to_item(&self) -> Option<Item> {
                self.iter()
                    .all(|c| c.is_finite())
                    .then(|| Item::Value(Value::Vector(self.to_vec())))
            }
        }
        impl FromHidl for [f32; $n] {
            fn from_hidl(value: &Value) -> Option<Self> {
                match value {
                    Value::Vector(v) => v.as_slice().try_into().ok(),
                    _ => None,
                }
            }
        }
    )*};
}
vectors!(2, 3, 4);

impl<T: ToHidl> ToHidl for Option<T> {
    fn to_item(&self) -> Option<Item> {
        match self {
            Some(inner) => inner.to_item(),
            None => Some(Item::Value(Value::Null)),
        }
    }
}
impl<T: FromHidl> FromHidl for Option<T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        match value {
            Value::Null => Some(None),
            other => T::from_hidl(other).map(Some),
        }
    }
}

impl<T: ToHidl + ?Sized> ToHidl for Box<T> {
    fn to_item(&self) -> Option<Item> {
        (**self).to_item()
    }
}
impl<T: FromHidl> FromHidl for Box<T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        T::from_hidl(value).map(Box::new)
    }
}

/// A list of what has comments is a list of objects with them, otherwise a plain list. What can't be written is
/// left out.
fn list_item<'a, T: ToHidl + 'a>(items: impl Iterator<Item = &'a T>) -> Item {
    let written: Vec<Item> = items.filter_map(ToHidl::to_item).collect();
    if !written.is_empty() && written.iter().all(|i| matches!(i, Item::Object(_))) {
        Item::Objects(
            written
                .into_iter()
                .filter_map(|i| match i {
                    Item::Object(o) => Some(o),
                    _ => None,
                })
                .collect(),
        )
    } else {
        Item::Value(Value::Array(written.iter().map(Item::to_value).collect()))
    }
}

/// What a value holds as a list of items: a list, or a vector read as its numbers.
fn elements(value: &Value) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items.clone()),
        Value::Vector(v) => Some(v.iter().map(|n| Value::Number(f64::from(*n))).collect()),
        _ => None,
    }
}

/// Items that can't be read as the element type are left out of what is read, as C# leaves them.
fn read_all<T: FromHidl>(value: &Value) -> Option<Vec<T>> {
    Some(elements(value)?.iter().filter_map(T::from_hidl).collect())
}

impl<T: ToHidl> ToHidl for Vec<T> {
    fn to_item(&self) -> Option<Item> {
        Some(list_item(self.iter()))
    }
}
impl<T: FromHidl> FromHidl for Vec<T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        read_all(value)
    }
}
impl<T: ToHidl> ToHidl for [T] {
    fn to_item(&self) -> Option<Item> {
        Some(list_item(self.iter()))
    }
}
impl<T: ToHidl> ToHidl for BTreeSet<T> {
    fn to_item(&self) -> Option<Item> {
        Some(list_item(self.iter()))
    }
}
impl<T: FromHidl + Ord> FromHidl for BTreeSet<T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        read_all::<T>(value).map(|v| v.into_iter().collect())
    }
}
impl<T: ToHidl + Ord> ToHidl for HashSet<T> {
    fn to_item(&self) -> Option<Item> {
        // Sorted, a file written twice is the same file
        let mut sorted: Vec<&T> = self.iter().collect();
        sorted.sort();
        Some(list_item(sorted.into_iter()))
    }
}
impl<T: FromHidl + Eq + std::hash::Hash> FromHidl for HashSet<T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        read_all::<T>(value).map(|v| v.into_iter().collect())
    }
}

fn map_item<'a, T: ToHidl + 'a>(entries: impl Iterator<Item = (&'a String, &'a T)>) -> Item {
    let mut object = HidlObject::new();
    for (key, value) in entries {
        if let Some(item) = value.to_item() {
            object = object.add(key, item);
        }
    }
    Item::Object(object)
}

fn read_map<T: FromHidl>(value: &Value) -> Option<Vec<(String, T)>> {
    match value {
        Value::Object(entries) => Some(
            entries
                .iter()
                .filter_map(|(k, v)| T::from_hidl(v).map(|t| (k.clone(), t)))
                .collect(),
        ),
        _ => None,
    }
}

impl<T: ToHidl> ToHidl for BTreeMap<String, T> {
    fn to_item(&self) -> Option<Item> {
        Some(map_item(self.iter()))
    }
}
impl<T: FromHidl> FromHidl for BTreeMap<String, T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        read_map(value).map(|v| v.into_iter().collect())
    }
}
impl<T: ToHidl> ToHidl for HashMap<String, T> {
    fn to_item(&self) -> Option<Item> {
        let mut sorted: Vec<(&String, &T)> = self.iter().collect();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        Some(map_item(sorted.into_iter()))
    }
}
impl<T: FromHidl> FromHidl for HashMap<String, T> {
    fn from_hidl(value: &Value) -> Option<Self> {
        read_map(value).map(|v| v.into_iter().collect())
    }
}

/// The value of a key in an object, the exact name first and then the same without regard to case.
pub fn member<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let Value::Object(entries) = value else {
        return None;
    };
    entries
        .iter()
        .find(|(k, _)| k == key)
        .or_else(|| entries.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)))
        .map(|(_, v)| v)
}

/// Writes a type's members, see the module docs. `Type { field [as "name"] [=> "comment"], ... }` makes `Type` a
/// [`ToHidl`] (an object with the comments over its keys) and a [`FromHidl`] (`Default` and then what is read put
/// in place of it, so a key the value doesn't have leaves the field as the default made it). A field that is
/// not listed is not written and not read. Fields whose type is a [`hidl_data!`] type nest with their comments.
#[macro_export]
macro_rules! hidl_data {
    ($ty:ty { $( $field:ident $(as $name:literal)? $(=> $comment:literal)? ),* $(,)? }) => {
        impl $crate::ToHidl for $ty {
            fn to_item(&self) -> Option<$crate::Item> {
                #[allow(unused_mut)]
                let mut object = $crate::HidlObject::new();
                $(
                    if let Some(item) = $crate::ToHidl::to_item(&self.$field) {
                        let key = $crate::hidl_data!(@key $field $(, $name)?);
                        object = object.add_noted(
                            &key,
                            item,
                            $crate::hidl_data!(@note $($comment)?),
                        );
                    }
                )*
                Some($crate::Item::Object(object))
            }
        }

        impl $crate::FromHidl for $ty
        where
            $ty: Default,
        {
            fn from_hidl(value: &$crate::Value) -> Option<Self> {
                let mut read = <$ty as Default>::default();
                $crate::FromHidl::populate(&mut read, value).then_some(read)
            }

            fn populate(&mut self, value: &$crate::Value) -> bool {
                if !matches!(value, $crate::Value::Object(_)) {
                    return false;
                }
                $(
                    let key = $crate::hidl_data!(@key $field $(, $name)?);
                    if let Some(found) = $crate::member(value, &key) {
                        $crate::FromHidl::populate(&mut self.$field, found);
                    }
                )*
                true
            }
        }
    };
    (@key $field:ident) => { $crate::snake_case(stringify!($field)) };
    (@key $field:ident, $name:literal) => { ::std::string::String::from($name) };
    (@note) => { "" };
    (@note $comment:literal) => { $comment };
}

/// Makes a fieldless enum a [`ToHidl`] and a [`FromHidl`] by its variants' snake_case names (`Enum { Fast,
/// SlowMotion as "slow" }`). A name is read without regard to case; a number is the variant in the order they are
/// listed, as the C# enum's own number is.
#[macro_export]
macro_rules! hidl_enum {
    ($ty:ty { $( $variant:ident $(as $name:literal)? ),* $(,)? }) => {
        impl $crate::ToHidl for $ty {
            fn to_item(&self) -> Option<$crate::Item> {
                let name = match self {
                    $( <$ty>::$variant => $crate::hidl_data!(@key $variant $(, $name)?), )*
                };
                Some($crate::Item::Value($crate::Value::String(name)))
            }
        }

        impl $crate::FromHidl for $ty {
            fn from_hidl(value: &$crate::Value) -> Option<Self> {
                match value {
                    $crate::Value::String(text) => {
                        $(
                            if text.eq_ignore_ascii_case(&$crate::hidl_data!(@key $variant $(, $name)?))
                                || text.eq_ignore_ascii_case(stringify!($variant))
                            {
                                return Some(<$ty>::$variant);
                            }
                        )*
                        None
                    }
                    $crate::Value::Number(n) if n.fract() == 0.0 && *n >= 0.0 => {
                        let mut index = 0.0;
                        $(
                            if *n == index {
                                return Some(<$ty>::$variant);
                            }
                            index += 1.0;
                        )*
                        let _ = index;
                        None
                    }
                    _ => None,
                }
            }
        }
    };
}

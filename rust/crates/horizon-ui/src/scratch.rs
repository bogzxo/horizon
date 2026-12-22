//! Lists that are only needed for the length of a call, kept from one call to the next so that a frame that
//! does what the last one did takes nothing from the heap.

use crate::WidgetId;
use horizon_core::Rect;
use horizon_graphics::PositionedGlyph;
use horizon_layout::Item;
use horizon_syntax::SyntaxSpan;
use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::thread::LocalKey;

/// Lists of a type that are kept for the next caller, on each thread.
const MOST_KEPT: usize = 32;
/// A list that grew past this many bytes is let go of.
const MOST_BYTES: usize = 1 << 18;

pub(crate) trait Pooled: Sized + 'static {
    fn pool() -> &'static LocalKey<RefCell<Vec<Vec<Self>>>>;
}

macro_rules! pooled {
    ($($item:ty),* $(,)?) => {$(
        impl $crate::scratch::Pooled for $item {
            fn pool() -> &'static std::thread::LocalKey<std::cell::RefCell<Vec<Vec<Self>>>> {
                thread_local! {
                    static POOL: std::cell::RefCell<Vec<Vec<$item>>> =
                        const { std::cell::RefCell::new(Vec::new()) };
                }
                &POOL
            }
        }
    )*};
}
pub(crate) use pooled;

pooled!(WidgetId, Item, bool, Rect, (f32, f32), PositionedGlyph, SyntaxSpan);

/// An empty list to fill and use, which goes back to be used again when it is dropped.
#[derive(Debug)]
pub(crate) struct Scratch<T: Pooled>(Vec<T>);

impl<T: Pooled> Scratch<T> {
    pub fn new() -> Self {
        let kept = T::pool().try_with(|pool| pool.borrow_mut().pop());
        Self(kept.ok().flatten().unwrap_or_default())
    }
}

impl<T: Pooled> Drop for Scratch<T> {
    fn drop(&mut self) {
        self.0.clear();
        let bytes = self.0.capacity() * size_of::<T>();
        if bytes == 0 || bytes > MOST_BYTES {
            return;
        }
        let list = std::mem::take(&mut self.0);
        let _ = T::pool().try_with(|pool| {
            let mut pool = pool.borrow_mut();
            if pool.len() < MOST_KEPT {
                pool.push(list);
            }
        });
    }
}

impl<T: Pooled> Deref for Scratch<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.0
    }
}

impl<T: Pooled> DerefMut for Scratch<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        &mut self.0
    }
}

impl<T: Pooled> FromIterator<T> for Scratch<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> Self {
        let mut list = Self::new();
        list.extend(items);
        list
    }
}

/// Goes over a list from either end, and gives it back when done.
pub(crate) struct Drained<T: Pooled> {
    list: Scratch<T>,
    front: usize,
    back: usize,
}

impl<T: Pooled + Clone> Iterator for Drained<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        let at = self.front;
        (at < self.back).then(|| {
            self.front += 1;
            self.list[at].clone()
        })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.back - self.front;
        (left, Some(left))
    }
}

impl<T: Pooled + Clone> DoubleEndedIterator for Drained<T> {
    fn next_back(&mut self) -> Option<T> {
        (self.front < self.back).then(|| {
            self.back -= 1;
            self.list[self.back].clone()
        })
    }
}

impl<T: Pooled + Clone> ExactSizeIterator for Drained<T> {}

impl<T: Pooled + Clone> IntoIterator for Scratch<T> {
    type Item = T;
    type IntoIter = Drained<T>;
    fn into_iter(self) -> Drained<T> {
        let back = self.len();
        Drained {
            list: self,
            front: 0,
            back,
        }
    }
}

/// A whole number written without a string of its own.
pub(crate) struct Digits {
    text: [u8; 20],
    start: usize,
}

impl Digits {
    pub fn of(mut value: usize) -> Self {
        let mut digits = Self {
            text: [b'0'; 20],
            start: 20,
        };
        while value > 0 || digits.start == 20 {
            digits.start -= 1;
            digits.text[digits.start] = b'0' + (value % 10) as u8;
            value /= 10;
        }
        digits
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.text[self.start..]).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_list_is_the_next_one_and_empty() {
        let mut list = Scratch::<(f32, f32)>::new();
        list.extend([(1., 2.); 40]);
        let (at, capacity) = (list.as_ptr(), list.capacity());
        let other = Scratch::<(f32, f32)>::new();
        assert_ne!(other.as_ptr(), at);
        drop(list);
        let again = Scratch::<(f32, f32)>::new();
        assert!(again.is_empty());
        assert_eq!((again.as_ptr(), again.capacity()), (at, capacity));
    }

    #[test]
    fn a_list_goes_from_either_end() {
        let list: Scratch<bool> = [true, false, false].into_iter().collect();
        let mut items = list.into_iter();
        assert_eq!(items.next_back(), Some(false));
        assert_eq!(items.next(), Some(true));
        assert_eq!(items.len(), 1);
        assert_eq!((items.next(), items.next(), items.next_back()), (Some(false), None, None));
    }

    #[test]
    fn digits_are_what_to_string_gives() {
        for value in [0, 1, 9, 10, 42, 100, 99_999, usize::MAX] {
            assert_eq!(Digits::of(value).as_str(), value.to_string());
        }
    }
}

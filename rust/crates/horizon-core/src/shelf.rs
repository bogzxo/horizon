//! Sharing what is large and seldom changes between many snapshots of a game.
//!
//! A game that can go back in time keeps a snapshot of each tick. The pixels of a picture, the file of a font and the cells of
//! a map would be in every one of them. While a [`Shelf`] is filled, such a value writes only its number on the shelf,
//! and the shelf holds on to the value. Without a shelf it writes itself in full, so a snapshot that has to stand on its
//! own still does.
//!
//! [`shared`] does it for a field that is an [`Arc`], [`Kept`] for a value that is also written to, and [`put`] and [`get`]
//! are for a type with its own way.
use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    fmt,
    ops::{Deref, DerefMut},
    sync::Arc,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

type Thing = Arc<dyn Any + Send + Sync>;

/// What a snapshot refers to instead of having a copy of it.
#[derive(Clone, Default)]
pub struct Shelf(Arc<[Thing]>);

#[derive(Default)]
enum Open {
    #[default]
    None,
    /// With the number of each thing, by its type and where it is.
    ToFill(Vec<Thing>, HashMap<(TypeId, usize), u32>),
    ToRead(Shelf),
}

thread_local! {
    static OPEN: RefCell<Open> = const { RefCell::new(Open::None) };
}

/// Puts the shelf back that was open before, also after a panic.
struct Before(Option<Open>);
impl Before {
    fn open(shelf: Open) -> Self {
        Self(Some(OPEN.replace(shelf)))
    }

    /// Gives the shelf that was open until now.
    fn close(mut self) -> Open {
        self.0.take().map_or(Open::None, |before| OPEN.replace(before))
    }
}
impl Drop for Before {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            OPEN.set(before);
        }
    }
}

impl Shelf {
    /// Gives a new shelf with what `write` put on it.
    pub fn fill<R>(write: impl FnOnce() -> R) -> (R, Self) {
        let before = Before::open(Open::ToFill(Vec::new(), HashMap::new()));
        let result = write();
        let things = match before.close() {
            Open::ToFill(things, _) => things,
            Open::None | Open::ToRead(_) => Vec::new(),
        };
        (result, Self(things.into()))
    }

    /// Runs `read` with this shelf open.
    pub fn open<R>(&self, read: impl FnOnce() -> R) -> R {
        let before = Before::open(Open::ToRead(self.clone()));
        let result = read();
        before.close();
        result
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether both hold the very same things.
    pub fn is_same(&self, other: &Self) -> bool {
        self.len() == other.len() && self.0.iter().zip(&*other.0).all(|(a, b)| Arc::ptr_eq(a, b))
    }
}

impl fmt::Debug for Shelf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Shelf of {}", self.len())
    }
}

/// The number of a thing on the shelf that is being filled, or none when there is no such shelf. `at` tells the things of
/// one type apart, and `make` is only called for one that isn't there yet.
///
/// Whoever is at `at` has to live as long as the thing that `make` gives, or another could come to be at the same place.
pub fn put<T: Any + Send + Sync>(at: usize, make: impl FnOnce() -> Arc<T>) -> Option<u32> {
    let key = (TypeId::of::<T>(), at);
    let known = OPEN.with_borrow(|open| match open {
        Open::ToFill(_, numbers) => Some(numbers.get(&key).copied()),
        Open::None | Open::ToRead(_) => None,
    })?;
    if known.is_some() {
        return known;
    }
    // `make` may put things there itself.
    let thing = make();
    OPEN.with_borrow_mut(|open| match open {
        Open::ToFill(things, numbers) => {
            let number = u32::try_from(things.len()).ok()?;
            things.push(thing);
            numbers.insert(key, number);
            Some(number)
        }
        Open::None | Open::ToRead(_) => None,
    })
}

/// Whether a snapshot is being read that has a shelf. What it is read from then has a number.
pub fn is_read() -> bool {
    OPEN.with_borrow(|open| matches!(open, Open::ToRead(_)))
}

/// The thing with this number on the shelf that is being read.
pub fn get<T: Any + Send + Sync>(number: u32) -> Option<Arc<T>> {
    let thing = OPEN.with_borrow(|open| match open {
        Open::ToRead(shelf) => shelf.0.get(number as usize).cloned(),
        Open::None | Open::ToFill(..) => None,
    })?;
    thing.downcast().ok()
}

/// [`get`] of the number that `from` has next.
pub fn take<'de, T: Any + Send + Sync, D: Deserializer<'de>>(from: D) -> Result<Arc<T>, D::Error> {
    let number = u32::deserialize(from)?;
    get(number).ok_or_else(|| D::Error::custom(format!("nothing of this kind has the number {number} on the shelf")))
}

/// For a field that is an [`Arc`], as `#[serde(with = "horizon_core::shelf::shared")]`.
pub mod shared {
    use super::*;

    pub fn serialize<T: Any + Send + Sync + Serialize, S: Serializer>(value: &Arc<T>, to: S) -> Result<S::Ok, S::Error> {
        match put(Arc::as_ptr(value).addr(), || value.clone()) {
            Some(number) => number.serialize(to),
            None => (**value).serialize(to),
        }
    }

    pub fn deserialize<'de, T, D>(from: D) -> Result<Arc<T>, D::Error>
    where
        T: Any + Send + Sync + Deserialize<'de>,
        D: Deserializer<'de>,
    {
        if is_read() { take(from) } else { T::deserialize(from).map(Arc::new) }
    }
}

/// A value that snapshots and clones share until one of them writes to it. Writing copies it then, once.
#[derive(Default)]
pub struct Kept<T>(Arc<T>);

impl<T> Kept<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value))
    }

    /// Whether both are the same one in memory.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T> Clone for Kept<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> From<T> for Kept<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: fmt::Debug> fmt::Debug for Kept<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T> Deref for Kept<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for Kept<T> {
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<'a, T> IntoIterator for &'a Kept<Vec<T>> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut Kept<Vec<T>> {
    type Item = &'a mut T;
    type IntoIter = std::slice::IterMut<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

impl<T: Any + Send + Sync + Serialize> Serialize for Kept<T> {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        shared::serialize(&self.0, to)
    }
}

impl<'de, T: Any + Send + Sync + Deserialize<'de>> Deserialize<'de> for Kept<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        shared::deserialize(from).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thing_is_on_the_shelf_once_and_comes_back_as_itself() {
        let picture = Arc::new(vec![1u8; 1000]);
        let numbers = || [0, 1].map(|_| put(Arc::as_ptr(&picture).addr(), || picture.clone()));
        assert_eq!(numbers(), [None, None], "no shelf is open");
        let (found, shelf) = Shelf::fill(numbers);
        assert_eq!((found, shelf.len()), ([Some(0), Some(0)], 1));
        assert!(!is_read());
        assert!(get::<Vec<u8>>(0).is_none(), "the shelf is closed again");
        shelf.open(|| {
            assert!(Arc::ptr_eq(&get(0).unwrap(), &picture));
            assert!(get::<Vec<u16>>(0).is_none(), "of another type");
            assert!(get::<Vec<u8>>(1).is_none());
        });
    }

    #[test]
    fn a_shelf_within_another_leaves_that_one_open() {
        let (a, b) = (Arc::new(1u32), Arc::new(2u32));
        let (inner, outer) = Shelf::fill(|| {
            put(1, || a.clone());
            let ((), inner) = Shelf::fill(|| assert_eq!(put(2, || b.clone()), Some(0)));
            assert_eq!(put(2, || b.clone()), Some(1));
            inner
        });
        assert_eq!((inner.len(), outer.len()), (1, 2));

        let failed = std::panic::catch_unwind(|| Shelf::fill(|| panic!("while it is written")));
        assert!(failed.is_err());
        assert_eq!(put(1, || a.clone()), None, "a panic closes it too");
    }

    #[test]
    fn writing_copies_what_is_shared() {
        let mut cells = Kept::new(vec![0; 8]);
        let before = cells.clone();
        assert!(cells.is_same(&before));
        cells[3] = 7;
        assert_eq!((cells[3], before[3]), (7, 0));
        assert!(!cells.is_same(&before));
    }
}

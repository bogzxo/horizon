//! Compiles shaders side by side. A pipeline takes up to a second, the drivers and their compilers work on any
//! thread, and nothing waits for the device meanwhile. In the browser everything runs one after the other.

#[cfg(not(target_arch = "wasm32"))]
pub use threads::{array_at_once, at_once, join, one_by_one};

/// What another thread can take over. In the browser there is none, and nothing of the graphics card could go to it.
#[cfg(not(target_arch = "wasm32"))]
pub trait Movable: Send {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send> Movable for T {}
#[cfg(target_arch = "wasm32")]
pub trait Movable {}
#[cfg(target_arch = "wasm32")]
impl<T> Movable for T {}

/// `make` for every number below `count`, in this order.
#[cfg(target_arch = "wasm32")]
pub fn at_once<T>(count: usize, make: impl Fn(usize) -> T) -> Vec<T> {
    (0..count).map(make).collect()
}
#[cfg(target_arch = "wasm32")]
pub fn array_at_once<T, const N: usize>(make: impl Fn(usize) -> T) -> [T; N] {
    std::array::from_fn(make)
}
#[cfg(target_arch = "wasm32")]
pub fn join<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}

#[cfg(not(target_arch = "wasm32"))]
mod threads {
    use std::panic::resume_unwind;
    use std::sync::{Condvar, Mutex, PoisonError};

    /// How many more may compile. All passes share it, and it leaves two cores to the window.
    static FREE: Mutex<Option<usize>> = Mutex::new(None);
    static GIVEN_BACK: Condvar = Condvar::new();

    thread_local! {
        static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// From here on this thread compiles by itself, for one beside a game that is being played, which needs the other cores.
    pub fn one_by_one() {
        ALONE.set(true);
    }

    struct Place;

    impl Place {
        fn take() -> Self {
            let mut free = FREE.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                let cores = || std::thread::available_parallelism().map_or(1, |cores| cores.get().saturating_sub(2).max(1));
                let left = free.get_or_insert_with(cores);
                if *left > 0 {
                    *left -= 1;
                    return Self;
                }
                free = GIVEN_BACK.wait(free).unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            if let Some(free) = FREE.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                *free += 1;
            }
            GIVEN_BACK.notify_one();
        }
    }

    /// `make` for every number below `count`, in this order. It must not call this again, whose places it holds.
    pub fn at_once<T: Send>(count: usize, make: impl Fn(usize) -> T + Sync) -> Vec<T> {
        if ALONE.get() {
            return (0..count).map(make).collect();
        }
        let make = &make;
        std::thread::scope(|scope| {
            let run = |at| {
                scope.spawn(move || {
                    crate::priority::behind(false);
                    let _place = Place::take();
                    make(at)
                })
            };
            let running: Vec<_> = (0..count).map(run).collect();
            running.into_iter().map(|thread| thread.join().unwrap_or_else(|panic| resume_unwind(panic))).collect()
        })
    }

    /// The same for a number that is known.
    pub fn array_at_once<T: Send, const N: usize>(make: impl Fn(usize) -> T + Sync) -> [T; N] {
        at_once(N, make).try_into().unwrap_or_else(|_| unreachable!("there are as many as were asked for"))
    }

    /// Both at the same time.
    pub fn join<A: Send, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
        if ALONE.get() {
            return (a(), b());
        }
        std::thread::scope(|scope| {
            let a = scope.spawn(|| {
                crate::priority::behind(false);
                a()
            });
            let b = b();
            (a.join().unwrap_or_else(|panic| resume_unwind(panic)), b)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{array_at_once, at_once, join, one_by_one};

    #[test]
    fn what_is_made_at_once_keeps_its_order() {
        let ((many, few), other) = join(|| join(|| at_once(100, |i| i * 2), || at_once(3, |i| i)), || at_once(50, |i| i + 1));
        assert_eq!(many, (0..100).map(|i| i * 2).collect::<Vec<_>>());
        assert_eq!((few, other), (vec![0, 1, 2], (1..=50).collect()));
        assert!(at_once(0, |i| i).is_empty());
        assert_eq!(array_at_once(|i| i * 3), [0, 3, 6]);
    }

    #[cfg(windows)]
    #[test]
    fn those_that_compile_for_a_later_scene_come_after_the_window() {
        use thread_priority::{ThreadPriority, WinAPIThreadPriority as Of, get_current_thread_priority as now};
        let window = now().unwrap();
        assert_eq!(at_once(2, |_| now().unwrap()), [window; 2]);
        assert_eq!(join(|| now().unwrap(), || now().unwrap()), (window, window));
        let ahead = std::thread::spawn(|| {
            crate::priority::behind(true);
            now().unwrap()
        });
        assert_eq!(ahead.join().unwrap(), ThreadPriority::Os(Of::BelowNormal.into()));
        assert_eq!(now().unwrap(), window);
    }

    #[test]
    fn a_thread_beside_a_game_takes_no_other() {
        let thread = || std::thread::current().id();
        std::thread::spawn(move || {
            one_by_one();
            assert_eq!(at_once(3, |_| thread()), [thread(); 3]);
            assert_eq!(join(thread, thread), (thread(), thread()));
        })
        .join()
        .unwrap();
        assert!(!at_once(3, |_| thread()).contains(&thread()));
    }
}

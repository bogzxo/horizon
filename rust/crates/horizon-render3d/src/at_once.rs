//! Compiles shaders side by side. A pipeline takes up to a second, the drivers and their compilers work on any
//! thread, and nothing waits for the device meanwhile. In the browser everything runs one after the other.

#[cfg(not(target_arch = "wasm32"))]
pub use threads::{at_once, join};

/// `make` for every number below `count`, in this order.
#[cfg(target_arch = "wasm32")]
pub fn at_once<T>(count: usize, make: impl Fn(usize) -> T) -> Vec<T> {
    (0..count).map(make).collect()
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
        let make = &make;
        std::thread::scope(|scope| {
            let run = |at| {
                scope.spawn(move || {
                    let _place = Place::take();
                    make(at)
                })
            };
            let running: Vec<_> = (0..count).map(run).collect();
            running.into_iter().map(|thread| thread.join().unwrap_or_else(|panic| resume_unwind(panic))).collect()
        })
    }

    /// Both at the same time.
    pub fn join<A: Send, B>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B) -> (A, B) {
        std::thread::scope(|scope| {
            let a = scope.spawn(a);
            let b = b();
            (a.join().unwrap_or_else(|panic| resume_unwind(panic)), b)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{at_once, join};

    #[test]
    fn what_is_made_at_once_keeps_its_order() {
        let ((many, few), other) = join(|| join(|| at_once(100, |i| i * 2), || at_once(3, |i| i)), || at_once(50, |i| i + 1));
        assert_eq!(many, (0..100).map(|i| i * 2).collect::<Vec<_>>());
        assert_eq!((few, other), (vec![0, 1, 2], (1..=50).collect()));
        assert!(at_once(0, |i| i).is_empty());
    }
}

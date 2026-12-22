//! A time limit for a script, the way the C# plugin gives each call a second at most.
//!
//! The interpreter stops with an error when a flag is set (`Runtime::with_cancel`). A [`Guard`] owns that flag and, on
//! native targets, one watcher thread that sets it when a limited call runs too long. The thread is started by the
//! first call that has a limit and stops when the guard is dropped. Where there are no threads and no clock
//! (`wasm32-unknown-unknown`) a call has no limit, as the interpreter's own stack and recursion limits are all there is.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Condvar, Mutex};
#[cfg(not(target_arch = "wasm32"))]
use std::thread::JoinHandle;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
struct Timer {
    deadline: Option<Instant>,
    quit: bool,
}

#[cfg(not(target_arch = "wasm32"))]
struct Watcher {
    state: Arc<(Mutex<Timer>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

/// The flag a runtime stops on and what sets it.
pub struct Guard {
    cancel: Arc<AtomicBool>,
    #[cfg(not(target_arch = "wasm32"))]
    watcher: Option<Watcher>,
}

impl Default for Guard {
    fn default() -> Self {
        Self::new()
    }
}

impl Guard {
    #[must_use]
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            #[cfg(not(target_arch = "wasm32"))]
            watcher: None,
        }
    }

    /// The flag to give `Runtime::with_cancel`.
    #[must_use]
    pub fn flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Runs `run`, stopping the script it runs if it takes longer than `limit`. The second is whether it was stopped.
    pub fn limited<T>(&mut self, limit: Option<Duration>, run: impl FnOnce() -> T) -> (T, bool) {
        self.cancel.store(false, Ordering::SeqCst);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(limit) = limit {
            let watcher = self
                .watcher
                .get_or_insert_with(|| Watcher::start(&self.cancel));
            watcher.arm(Some(Instant::now() + limit));
            let result = run();
            watcher.arm(None);
            let stopped = self.cancel.swap(false, Ordering::SeqCst);
            return (result, stopped);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = limit;
        (run(), false)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Watcher {
    fn start(cancel: &Arc<AtomicBool>) -> Self {
        let state = Arc::new((Mutex::new(Timer::default()), Condvar::new()));
        let shared = Arc::clone(&state);
        let cancel = Arc::clone(cancel);
        let thread = std::thread::Builder::new()
            .name("hidl-limit".to_owned())
            .spawn(move || Self::watch(&shared, &cancel))
            .ok();
        Self { state, thread }
    }

    fn watch(state: &(Mutex<Timer>, Condvar), cancel: &AtomicBool) {
        let (lock, wake) = state;
        let Ok(mut timer) = lock.lock() else {
            return;
        };
        loop {
            if timer.quit {
                return;
            }
            match timer.deadline {
                None => {
                    timer = match wake.wait(timer) {
                        Ok(timer) => timer,
                        Err(_) => return,
                    };
                }
                Some(deadline) => {
                    let now = Instant::now();
                    if now >= deadline {
                        cancel.store(true, Ordering::SeqCst);
                        timer.deadline = None;
                    } else {
                        timer = match wake.wait_timeout(timer, deadline - now) {
                            Ok((timer, _)) => timer,
                            Err(_) => return,
                        };
                    }
                }
            }
        }
    }

    fn arm(&self, deadline: Option<Instant>) {
        let (lock, wake) = &*self.state;
        if let Ok(mut timer) = lock.lock() {
            timer.deadline = deadline;
            wake.notify_one();
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Watcher {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        if let Ok(mut timer) = lock.lock() {
            timer.quit = true;
            wake.notify_one();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

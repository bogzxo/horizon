//! A part of the renderer that is made when a scene first needs it.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex, TryLockError};

use crate::resources::Gpu;

/// Pipelines and what goes with them. Compiling them takes up to a second, so while a window goes on they are made on a
/// thread of their own, in a browser with a [`Rehearsal`](crate::Rehearsal), and what they draw is missing from the
/// picture until then. A tool or a test, which nobody watches, waits for them and has everything in its first frame.
pub struct Late<T> {
    made: Option<T>,
    #[cfg(not(target_arch = "wasm32"))]
    making: Option<std::thread::JoinHandle<Option<T>>>,
    #[cfg(target_arch = "wasm32")]
    making: Option<crate::Rehearsal>,
    /// Whether a window goes on meanwhile.
    beside: bool,
    /// Whether a frame has asked for it. The thread that makes it looks here too.
    #[cfg(not(target_arch = "wasm32"))]
    asked: Arc<AtomicBool>,
}

/// Those that nobody has asked for yet are made one after the other, so that they leave the cores to the window and to what a frame needs.
#[cfg(not(target_arch = "wasm32"))]
static TURN: Mutex<()> = Mutex::new(());

impl<T> Default for Late<T> {
    fn default() -> Self {
        Self {
            made: None,
            making: None,
            beside: false,
            #[cfg(not(target_arch = "wasm32"))]
            asked: Arc::default(),
        }
    }
}

impl<T> Late<T> {
    /// One that nobody makes ahead, and that holds up no frame if there is a `window` that goes on meanwhile.
    pub fn beside(window: bool) -> Self {
        Self { beside: window, ..Self::default() }
    }

    /// Ahead of the first frame, on a thread that may take its time. What isn't `needed` yet doesn't hold up the frame
    /// that needs it later.
    pub fn prepare(&mut self, needed: bool, new: impl FnOnce() -> T) {
        self.beside = true;
        if needed && self.making.is_none() {
            self.made.get_or_insert_with(new);
        }
    }

    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.made.is_some()
    }

    /// What is there already. It orders nothing.
    pub fn made(&self) -> Option<&T> {
        self.made.as_ref()
    }
    pub fn made_mut(&mut self) -> Option<&mut T> {
        self.made.as_mut()
    }

    /// Whether a frame waits for it. Not anymore once it is finished, even if nothing has asked for it since.
    pub fn is_making(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let (is_over, asked) = (std::thread::JoinHandle::is_finished, self.asked.load(Ordering::Relaxed));
        #[cfg(target_arch = "wasm32")]
        let (is_over, asked) = (crate::Rehearsal::is_over, true);
        asked && self.making.as_ref().is_some_and(|making| !is_over(making))
    }

    /// Whether the next frame that asks for it gets it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub fn is_there(&self) -> bool {
        self.made.is_some() || self.making.as_ref().is_some_and(std::thread::JoinHandle::is_finished)
    }

    /// `None` while its pipelines are compiled beside the page. Ask again in the next frame.
    #[cfg(target_arch = "wasm32")]
    pub fn get(&mut self, gpu: &Gpu, new: impl FnOnce(&Gpu) -> T) -> Option<&mut T> {
        if self.made.is_none() {
            match self.making.take() {
                Some(rehearsal) if !rehearsal.is_over() => self.making = Some(rehearsal),
                None if self.beside => self.making = Some(crate::Rehearsal::of(|| new(gpu))),
                // Until it is made the pipelines are kept, for the browser to find them.
                _rehearsal => self.made = Some(new(gpu)),
            }
        }
        self.made.as_mut()
    }

    /// Nothing is made for a later scene in a browser, where it would hold up the page.
    #[cfg(target_arch = "wasm32")]
    pub fn ahead(&mut self, _: &Gpu, _: impl FnOnce(&Gpu) -> T) {}
}

#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + 'static> Late<T> {
    /// `None` while it is made on its thread. Ask again in the next frame.
    pub fn get(&mut self, gpu: &Gpu, new: impl FnOnce(&Gpu) -> T + Send + 'static) -> Option<&mut T> {
        if self.made.is_none() {
            let gpu = gpu.clone();
            self.start(move || new(&gpu));
        }
        self.made.as_mut()
    }

    /// Makes it for a later scene, beside the window. No frame waits for it, and what a frame has asked for goes first.
    pub fn ahead(&mut self, gpu: &Gpu, new: impl FnOnce(&Gpu) -> T + Send + 'static) {
        let gpu = gpu.clone();
        self.order(move || new(&gpu));
    }

    fn order(&mut self, new: impl FnOnce() -> T + Send + 'static) {
        self.beside = true;
        if self.made.is_some() || self.making.is_some() {
            return;
        }
        let asked = self.asked.clone();
        let new = move || {
            let _turn = loop {
                // Whoever wanted it is gone.
                if Arc::strong_count(&asked) == 1 {
                    return None;
                }
                if asked.load(Ordering::Relaxed) {
                    break None;
                }
                match TURN.try_lock() {
                    Ok(turn) => break Some(turn),
                    Err(TryLockError::Poisoned(turn)) => break Some(turn.into_inner()),
                    Err(TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            };
            crate::at_once::one_by_one();
            crate::priority::behind();
            Some(new())
        };
        self.making = std::thread::Builder::new().name("3D pipelines".into()).spawn(new).ok();
    }

    fn start(&mut self, new: impl FnOnce() -> T + Send + 'static) {
        self.asked.store(true, Ordering::Relaxed);
        match self.making.take() {
            Some(thread) if thread.is_finished() => {
                self.made = thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            }
            Some(thread) => self.making = Some(thread),
            // Without a thread to be had, the next frame asks for one again.
            None if self.beside => {
                let new = || {
                    crate::at_once::one_by_one();
                    crate::priority::behind();
                    Some(new())
                };
                self.making = std::thread::Builder::new().name("3D pipelines".into()).spawn(new).ok();
            }
            None => self.made = Some(new()),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    #[test]
    fn a_tool_waits_and_a_window_does_not() {
        let mut tool = Late::default();
        tool.start(|| 1);
        assert_eq!((tool.made, tool.is_making()), (Some(1), false));

        let mut window = Late::default();
        window.prepare(false, || 1);
        assert!(!window.is_made());
        let (go, wait) = channel();
        window.start(move || {
            wait.recv().unwrap();
            2
        });
        for _ in 0..3 {
            window.start(|| unreachable!("it is being made already"));
            assert_eq!((window.made, window.is_making()), (None, true));
        }
        go.send(()).unwrap();
        // It ends by itself, also if the scene that needed it is gone.
        while window.is_making() {
            std::thread::yield_now();
        }
        assert_eq!(window.made, None);
        window.start(|| unreachable!("it is made already"));
        assert_eq!((window.made, window.is_making()), (Some(2), false));
    }

    /// All in one test, because they share the turn.
    #[test]
    fn what_a_later_scene_may_need_holds_nothing_up() {
        let (go, wait) = channel::<()>();
        let mut first = Late::default();
        first.order(move || {
            wait.recv().unwrap();
            1
        });
        // It has the turn from here on.
        while TURN.try_lock().is_ok() {
            std::thread::yield_now();
        }
        let (mut second, mut third) = (Late::default(), Late::default());
        second.order(|| 2);
        let (told, made) = channel();
        third.order(move || told.send(()).unwrap());
        assert_eq!((first.is_making(), second.is_making(), first.is_there()), (false, false, false), "no frame waits for them");

        // A frame needs the second one now, and it doesn't wait for the first.
        while second.made.is_none() {
            second.start(|| unreachable!("it is ordered already"));
            std::thread::yield_now();
        }
        assert_eq!((second.made, first.is_there()), (Some(2), false));

        // One whose renderer is gone isn't made at all.
        drop(third);
        assert!(made.recv().is_err());

        go.send(()).unwrap();
        while !first.is_there() {
            std::thread::yield_now();
        }
        first.start(|| unreachable!("it is made already"));
        assert_eq!(first.made, Some(1));
    }

    #[test]
    fn what_the_first_scene_needs_is_there_at_once() {
        let mut late = Late::default();
        late.prepare(true, || 1);
        late.prepare(true, || unreachable!("it is made once"));
        assert_eq!(late.made, Some(1));
    }
}

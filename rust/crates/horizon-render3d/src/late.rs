//! A part of the renderer that is made when a scene first needs it.

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex, TryLockError};

use crate::resources::Gpu;

/// What is made before the first frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum First {
    /// Only what no frame can do without. The rest comes in beside the window as soon as a frame asks for it.
    Least,
    /// All that the world needs.
    World,
    /// Also what a later world may need.
    Any,
}

impl First {
    /// For a part that is made ahead only if the world `needs` it.
    pub fn needs(self, needs: bool) -> bool {
        needs && self != Self::Least
    }

    /// For a part that any later world may need.
    pub fn needs_or_may(self, needs: bool) -> bool {
        self == Self::Any || self.needs(needs)
    }
}

/// The time from when a renderer is made beside a window until its first scene is whole. Somebody waits for that scene, so its pipelines are
/// compiled on all cores and not one by one.
#[derive(Clone, Debug, Default)]
pub struct Start(std::sync::Arc<std::sync::atomic::AtomicU8>);

impl Start {
    const OVER: u8 = 0;
    const LOADS: u8 = 1;
    const LACKS: u8 = 2;

    pub fn begins(&self) {
        self.0.store(Self::LOADS, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn is_over(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed) == Self::OVER
    }
    /// Whether nothing but pipelines was missing in the last frame. The scene is all there, and what they draw comes in piece by piece.
    pub fn lacks_pipelines(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed) == Self::LACKS
    }
    /// After each frame. It is over after some in which nothing came and nothing was missing.
    pub fn goes_on(&self, calm: &mut u32, brings: bool, is_making: bool) {
        const CALM: u32 = 30;
        if self.is_over() {
            return;
        }
        *calm = if brings || is_making { 0 } else { *calm + 1 };
        let now = if *calm >= CALM { Self::OVER } else if is_making && !brings { Self::LACKS } else { Self::LOADS };
        self.0.store(now, std::sync::atomic::Ordering::Relaxed);
    }
}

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
            let alone = gpu.start.is_over();
            self.start_as(alone, move || new(&gpu));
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
            crate::priority::behind(true);
            Some(new())
        };
        self.making = std::thread::Builder::new().name("3D pipelines".into()).spawn(new).ok();
    }

    #[cfg(test)]
    fn start(&mut self, new: impl FnOnce() -> T + Send + 'static) {
        self.start_as(true, new);
    }

    /// `alone` it takes no other core.
    fn start_as(&mut self, alone: bool, new: impl FnOnce() -> T + Send + 'static) {
        self.asked.store(true, Ordering::Relaxed);
        match self.making.take() {
            Some(thread) if thread.is_finished() => {
                self.made = thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            }
            Some(thread) => self.making = Some(thread),
            // Without a thread to be had, the next frame asks for one again.
            None if self.beside => {
                let new = move || {
                    if alone {
                        crate::at_once::one_by_one();
                    }
                    crate::priority::behind(false);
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

    /// A note that says that something is still being made would else stay for ever.
    #[test]
    fn one_that_fails_is_waited_for_no_longer() {
        let mut late: Late<i32> = Late::default();
        late.prepare(false, || unreachable!());
        late.start_as(false, || panic!("the driver refuses it"));
        while late.is_making() {
            std::thread::yield_now();
        }
        let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| late.start(|| unreachable!("it is ordered already"))));
        assert_eq!(said.unwrap_err().downcast_ref::<&str>(), Some(&"the driver refuses it"));
        assert!(!late.is_making());
    }

    #[test]
    fn a_first_scene_is_whole_after_some_frames_that_lack_nothing() {
        let (start, mut calm) = (Start::default(), 0);
        start.goes_on(&mut calm, true, true);
        assert!(start.is_over(), "nobody waits for one");
        start.begins();
        let mut look = |brings, is_making| {
            start.goes_on(&mut calm, brings, is_making);
            (start.is_over(), start.lacks_pipelines())
        };
        assert_eq!([look(true, true), look(false, true), look(true, false), look(false, false)], [(false, false), (false, true), (false, false), (false, false)]);
        assert_eq!((0..40).filter(|_| !look(false, false).0).count(), 28);
        assert_eq!(look(false, true), (true, false), "a later scene compiles its pipelines one by one");
    }

    #[test]
    fn what_the_first_scene_needs_is_there_at_once() {
        let mut late = Late::default();
        late.prepare(true, || 1);
        late.prepare(true, || unreachable!("it is made once"));
        assert_eq!(late.made, Some(1));
        let mut later = Late::default();
        later.prepare(First::Least.needs(true), || 1);
        assert!(!later.is_made());
        assert_eq!([First::Least, First::World, First::Any].map(|first| [first.needs(true), first.needs(false), first.needs_or_may(false)]), [
            [false; 3],
            [true, false, false],
            [true, false, true],
        ]);
    }
}

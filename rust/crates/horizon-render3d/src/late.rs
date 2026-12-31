//! A part of the renderer that is made when a scene first needs it.

use crate::resources::Gpu;

/// Pipelines and what goes with them. Compiling them takes up to a second, so while a window goes on they are made on a
/// thread of their own, in a browser with a [`Rehearsal`](crate::Rehearsal), and what they draw is missing from the
/// picture until then. A tool or a test, which nobody watches, waits for them and has everything in its first frame.
pub struct Late<T> {
    made: Option<T>,
    #[cfg(not(target_arch = "wasm32"))]
    making: Option<std::thread::JoinHandle<T>>,
    #[cfg(target_arch = "wasm32")]
    making: Option<crate::Rehearsal>,
    /// Whether a window goes on meanwhile.
    beside: bool,
}

impl<T> Default for Late<T> {
    fn default() -> Self {
        Self {
            made: None,
            making: None,
            beside: false,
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

    /// Not anymore once it is finished, even if nothing has asked for it since.
    pub fn is_making(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let is_over = std::thread::JoinHandle::is_finished;
        #[cfg(target_arch = "wasm32")]
        let is_over = crate::Rehearsal::is_over;
        self.making.as_ref().is_some_and(|making| !is_over(making))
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

    fn start(&mut self, new: impl FnOnce() -> T + Send + 'static) {
        match self.making.take() {
            Some(thread) if thread.is_finished() => {
                self.made = Some(thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)));
            }
            Some(thread) => self.making = Some(thread),
            // Without a thread to be had, the next frame asks for one again.
            None if self.beside => {
                let new = || {
                    crate::at_once::one_by_one();
                    crate::priority::behind();
                    new()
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

    #[test]
    fn what_the_first_scene_needs_is_there_at_once() {
        let mut late = Late::default();
        late.prepare(true, || 1);
        late.prepare(true, || unreachable!("it is made once"));
        assert_eq!(late.made, Some(1));
    }
}

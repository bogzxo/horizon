//! A part of the renderer that is made when a scene first needs it.

use crate::resources::Gpu;

/// Pipelines and what goes with them. Compiling them takes up to a second, so while a window goes on they are made on a
/// thread of their own, and what they draw is missing from the picture until then. A tool or a test, which nobody
/// watches, waits for them and has everything in its first frame.
pub struct Late<T> {
    made: Option<T>,
    #[cfg(not(target_arch = "wasm32"))]
    making: Option<std::thread::JoinHandle<T>>,
    /// Whether a window goes on meanwhile.
    beside: bool,
}

impl<T> Default for Late<T> {
    fn default() -> Self {
        Self {
            made: None,
            #[cfg(not(target_arch = "wasm32"))]
            making: None,
            beside: false,
        }
    }
}

impl<T> Late<T> {
    /// Ahead of the first frame, on a thread that may take its time. What isn't `needed` yet doesn't hold up the frame
    /// that needs it later.
    pub fn prepare(&mut self, needed: bool, new: impl FnOnce() -> T) {
        self.beside = true;
        if needed && !self.is_making() {
            self.made.get_or_insert_with(new);
        }
    }

    #[cfg(test)]
    pub fn is_made(&self) -> bool {
        self.made.is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn is_making(&self) -> bool {
        self.making.is_some()
    }
    #[cfg(target_arch = "wasm32")]
    pub fn is_making(&self) -> bool {
        false
    }

    /// There are no threads in the browser.
    #[cfg(target_arch = "wasm32")]
    pub fn get(&mut self, gpu: &Gpu, new: impl FnOnce(&Gpu) -> T) -> Option<&mut T> {
        Some(self.made.get_or_insert_with(|| new(gpu)))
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
            None if self.beside => self.making = std::thread::Builder::new().name("3D pipelines".into()).spawn(new).ok(),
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
        while window.made.is_none() {
            window.start(|| unreachable!("it is being made already"));
            std::thread::yield_now();
        }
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

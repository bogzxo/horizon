//! The graphics device made on a thread of its own, beside the rest of a start.
//!
//! Finding the backends and opening the device takes longer than anything else a program does before
//! its first frame, and none of it needs the window. Only the surface does, and that is made last.
use super::RunError;
use crate::core::diagnostics::StartupTrace;
use crate::graphics::GraphicsDevice;
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

type Found = Result<(wgpu::Instance, GraphicsDevice), RunError>;

/// The format that a window's surface has on nearly every computer. The device doesn't know its window yet, and a
/// wrong guess costs a pipeline that nobody uses.
const USUAL: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

static BEGUN: Mutex<Option<JoinHandle<Found>>> = Mutex::new(None);

/// Begins to make the graphics device on a thread of its own. [`GameEngine::run`](crate::GameEngine::run)
/// does it by itself. A program that has something to do before that calls this first and has the
/// device sooner. Calling it again while a device waits for its window does nothing.
pub fn prepare_graphics() {
    let mut begun = BEGUN.lock().unwrap_or_else(PoisonError::into_inner);
    if begun.is_none() {
        // Without the thread the device is made when the window is there.
        *begun = std::thread::Builder::new()
            .name("graphics start".to_owned())
            .spawn(|| {
                let instance = super::Presenter::device_instance();
                StartupTrace::mark("graphics backends found");
                let gpu = pollster::block_on(super::Presenter::device(&instance, None))?;
                StartupTrace::mark("graphics device made");
                // Not on this thread, because the window waits for it.
                let warm = gpu.clone();
                let _ = std::thread::Builder::new()
                    .name("canvas start".to_owned())
                    .spawn(move || warm.warm_canvas(USUAL));
                Ok((instance, gpu))
            })
            .ok();
    }
}

/// The device that was begun, once it is there. `None` when there is none or it failed, and then the
/// usual way, which knows the window, finds one or says what is wrong.
pub(super) fn take() -> Option<(wgpu::Instance, GraphicsDevice)> {
    let begun = BEGUN.lock().unwrap_or_else(PoisonError::into_inner).take();
    begun?.join().ok()?.ok()
}

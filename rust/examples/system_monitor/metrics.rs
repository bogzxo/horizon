//! What the monitor measures, and what it says it cannot.
//!
//! Every figure here is read from somewhere real or is `None`. Nothing is simulated, smoothed into a better looking
//! number or made up to fill a card. The C# sample read the managed heap (`GC.GetTotalMemory`), the working set
//! (`Process.WorkingSet64`) and `ThreadPool.ThreadCount`. Rust has no collector. The engine supplies a platform-specific working set where available.
//!
//! | C# figure | Here |
//! | --- | --- |
//! | managed heap | not measured: the optional per-thread allocation counter measures cumulative allocation traffic, not live heap size. |
//! | working set | Windows process diagnostics or Linux and Android VmRSS through Horizon. Other hosts return None. |
//! | `ThreadPool.ThreadCount` | `std::thread::available_parallelism`, the logical CPUs the process may use, and the work scheduler's own counts when the host attached one. |
//! | `GC.CollectionCount` | there is nothing to count. |
//!
//! The sine wave the C# sample put in its CPU bar is replaced by the render loop's measured load (the share of the frame
//! budget a frame takes), which the engine's diagnostics hub reports.

use horizon::core::diagnostics::{DiagnosticsSnapshot, FrameStage};
use horizon::core::threading::WorkSchedulerStats;

/// One reading, taken every half second.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// Which reading this is, from 1.
    pub index: u64,
    /// The resident memory of the process in megabytes, `None` where the platform has no safe way to say.
    pub resident_mib: Option<f32>,
    /// What the render loop measured, `None` until a frame has been ended.
    pub render: Option<RenderFigures>,
    /// The engine's smoothed time per frame stage in milliseconds, `None` until a frame has been ended.
    pub stages: Option<[f64; FrameStage::COUNT]>,
    /// What the host's work scheduler says, `None` when none is attached to the engine's diagnostics.
    pub work: Option<WorkSchedulerStats>,
    /// Frames the engine has ended so far.
    pub frames: u64,
}

/// The render loop as the engine measured it.
#[derive(Clone, Copy, Debug)]
pub struct RenderFigures {
    pub fps: f64,
    pub frame_ms: f64,
    /// The share of the frame budget the frames use, 0 to 1 and over.
    pub load: f64,
}

impl Reading {
    /// Takes a reading from what the engine's diagnostics hub says now.
    pub fn take(index: u64, snapshot: Option<&DiagnosticsSnapshot>) -> Self {
        let render = snapshot
            .and_then(|s| s.render.as_ref())
            .map(|render| RenderFigures {
                fps: render.rate,
                frame_ms: render.work_ms,
                load: render.load,
            });
        Self {
            index,
            resident_mib: horizon::desktop::resident_bytes()
                .map(|bytes| (bytes as f64 / (1024.0 * 1024.0)) as f32),
            render,
            stages: snapshot.filter(|s| s.frames > 0).map(|s| s.stage_ms),
            work: snapshot.and_then(|s| s.work),
            frames: snapshot.map_or(0, |s| s.frames),
        }
    }
}

/// The logical CPUs the process may run on. `None` if the platform does not say.
pub fn logical_cpus() -> Option<usize> {
    std::thread::available_parallelism().ok().map(usize::from)
}

/// What this build runs on, from what the compiler knows: the OS and CPU the binary was built for.
pub fn platform() -> String {
    let kind = if cfg!(target_arch = "wasm32") {
        "browser (wasm32)"
    } else {
        std::env::consts::OS
    };
    format!("{kind} / {}", std::env::consts::ARCH)
}

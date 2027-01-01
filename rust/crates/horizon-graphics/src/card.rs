//! What a graphics card says about itself, for choosing how much a game asks of it.
//!

/// Snapshot taken at device selection. Using a stable value avoids resizing the
/// geometry pool in response to its own allocations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnifiedMemory {
    pub allocated: u64,
    pub recommended: u64,
}

impl UnifiedMemory {
    pub fn headroom(self) -> u64 {
        self.recommended.saturating_sub(self.allocated)
    }
}

/// The graphics card a program draws with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub kind: horizon_gpu::DeviceType,
    pub backend: horizon_gpu::Backend,
    /// Bytes of its own memory. `None` where nobody says it, as in a browser or on a Mac.
    pub memory: Option<u64>,
    /// Shared with the CPU. Kept separate from dedicated video memory.
    pub unified: Option<UnifiedMemory>,
}

impl Card {
    pub fn of(adapter: &horizon_gpu::Adapter) -> Self {
        let info = adapter.get_info();
        #[cfg(not(target_arch = "wasm32"))]
        let unified = adapter.unified_memory_budget().map(|(allocated, recommended)| UnifiedMemory { allocated, recommended });
        #[cfg(target_arch = "wasm32")]
        let unified = None;
        Self { name: info.name, kind: info.device_type, backend: info.backend, memory: memory(adapter), unified }
    }
}

/// Driver diagnostics after a failed acquire or presentation.
pub fn vulkan_refusals(adapter: &horizon_gpu::Adapter) -> String {
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    {
        let refusals = horizon_gpu::take_refusals();
        if refusals.is_empty() {
            return String::new();
        }
        let of = |refusal: &horizon_gpu::Refusal| {
            let file = refusal.file.replace('\\', "/");
            let file = file.rsplit_once("src/").map_or(file.as_str(), |(_, file)| file);
            format!("{} ({}) at {file}:{}", refusal.name, refusal.code, refusal.line)
        };
        let results: Vec<_> = refusals.iter().map(of).collect();
        let memory = adapter.memory_budget().map_or_else(
            || "GPU memory usage unknown".to_owned(),
            |(used, most)| format!("GPU memory used by this program: {} MiB of {} available", used >> 20, most >> 20),
        );
        format!(" Vulkan returned {}. {memory}.", results.join(", then "))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    {
        let _ = adapter;
        String::new()
    }
}

fn memory(adapter: &horizon_gpu::Adapter) -> Option<u64> {
    #[cfg(not(target_arch = "wasm32"))]
    { adapter.dedicated_memory() }
    #[cfg(target_arch = "wasm32")]
    { let _ = adapter; None }
}

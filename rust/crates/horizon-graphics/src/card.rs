//! What a graphics card says about itself, for choosing how much a game asks of it.
//!
//! wgpu keeps the size of the card's memory to itself, so it is read from the driver, through the adapter that wgpu lends
//! for this. Nothing is changed or kept there. These are the only four places for it, and the test
//! `unsafe_is_only_where_it_is_allowed` names them.
#![allow(unsafe_code)]

/// The graphics card a program draws with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub kind: wgpu::DeviceType,
    pub backend: wgpu::Backend,
    /// Bytes of its own memory. `None` where nobody says it, as in a browser or on a Mac.
    pub memory: Option<u64>,
}

impl Card {
    pub fn of(adapter: &wgpu::Adapter) -> Self {
        let info = adapter.get_info();
        Self { name: info.name, kind: info.device_type, backend: info.backend, memory: memory(adapter) }
    }
}

/// Why Vulkan gave up a device or a window's picture, for the log: the newest results that wgpu has no name for, the lines of
/// `vendor/wgpu-hal` that called, and how much of the card's memory is taken. Empty if there is nothing to say. Each result is
/// said once.
pub fn vulkan_refusals(adapter: &wgpu::Adapter) -> String {
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    {
        let refusals = wgpu::hal::vulkan::take_refusals();
        if refusals.is_empty() {
            return String::new();
        }
        let of = |refusal: &wgpu::hal::vulkan::Refusal| {
            let file = refusal.file.replace('\\', "/");
            let file = file.rsplit_once("src/").map_or(file.as_str(), |(_, file)| file);
            format!("{} ({}) at {file}:{}", refusal.name, refusal.code, refusal.line)
        };
        let results: Vec<_> = refusals.iter().map(of).collect();
        let memory = budget_on_vulkan(adapter).map_or_else(
            || "The driver doesn't say how much memory of the card is taken".to_owned(),
            |(used, most)| format!("This program has {} MiB of the card's memory and may have {}", used >> 20, most >> 20),
        );
        format!(" Vulkan said {}. {memory}.", results.join(", then "))
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    {
        let _ = adapter;
        String::new()
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "android"))]
fn budget_on_vulkan(adapter: &wgpu::Adapter) -> Option<(u64, u64)> {
    // SAFETY: the adapter is only borrowed for this line, and asking for its memory changes nothing.
    unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?.memory_budget()
}

fn memory(adapter: &wgpu::Adapter) -> Option<u64> {
    #[cfg(windows)]
    let found = on_dx12(adapter);
    #[cfg(not(windows))]
    let found = None;
    #[cfg(any(windows, target_os = "linux", target_os = "android"))]
    let found = found.or_else(|| on_vulkan(adapter));
    #[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
    let _ = adapter;
    found.filter(|bytes| *bytes > 0)
}

#[cfg(windows)]
fn on_dx12(adapter: &wgpu::Adapter) -> Option<u64> {
    // SAFETY: the adapter is only borrowed for this line, and asking for its description changes nothing.
    let found = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>()?.raw_adapter().GetDesc1() };
    found.ok().map(|card| card.DedicatedVideoMemory as u64)
}

#[cfg(any(windows, target_os = "linux", target_os = "android"))]
fn on_vulkan(adapter: &wgpu::Adapter) -> Option<u64> {
    // SAFETY: the adapter is only borrowed as long as `card` lives, and nothing of it is destroyed.
    let card = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
    let instance = card.shared_instance().raw_instance();
    // SAFETY: the physical device belongs to this instance, and both are alive through `card`.
    let memory = unsafe { instance.get_physical_device_memory_properties(card.raw_physical_device()) };
    // VK_MEMORY_HEAP_DEVICE_LOCAL_BIT. The largest one is the card's memory, a small one is a window into it.
    let own = memory.memory_heaps_as_slice().iter().filter(|heap| heap.flags.as_raw() & 1 != 0);
    own.map(|heap| heap.size).max()
}

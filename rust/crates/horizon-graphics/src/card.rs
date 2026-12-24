//! What a graphics card says about itself, for choosing how much a game asks of it.
//!
//! wgpu keeps the size of the card's memory to itself, so it is read from the driver, through the adapter that wgpu lends
//! for this. Nothing is changed or kept there. These are the only three places for it, and the test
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

//! What the program holds in its own heap, for the list of memory in the log. The rest of its main memory belongs to the
//! graphics driver, to threads and to the libraries, and nothing else tells the two apart.
#![allow(unsafe_code)]

/// In bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heap {
    pub used: u64,
    /// With what was given back and is kept for later.
    pub taken: u64,
}

impl Heap {
    /// `None` where nobody says it. It goes over the whole heap, so it isn't for every frame.
    pub fn now() -> Option<Self> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Memory::{GetProcessHeap, HEAP_SUMMARY, HeapSummary};
            let mut found = HEAP_SUMMARY { cb: size_of::<HEAP_SUMMARY>() as u32, ..Default::default() };
            // SAFETY: the heap of the process lives as long as it, and `found` has the size it says.
            let known = unsafe { HeapSummary(GetProcessHeap(), 0, &mut found) } != 0;
            known.then_some(Self { used: found.cbAllocated as u64, taken: found.cbCommitted as u64 })
        }
        #[cfg(not(windows))]
        None
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_heap_knows_what_was_taken_from_it() {
        // More than all other tests together take or give back meanwhile.
        // The compiler leaves out what nobody looks at.
        let many = std::hint::black_box(vec![1u8; 512 << 20]);
        let with = Heap::now().unwrap();
        assert!(with.used >= many.len() as u64 && with.taken >= with.used, "{with:?}");
        drop(many);
        let without = Heap::now().unwrap();
        assert!(without.used + (256 << 20) < with.used, "{without:?} after {with:?}");
    }
}

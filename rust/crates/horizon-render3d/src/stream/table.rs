//! Where each page is in the geometry heap, as the shaders read it. wgpu makes a buffer for every write, and one on DirectX 12
//! takes 64 KiB, however little is written. So the changes of a frame are gathered and go in few writes.

use crate::resources::Gpu;
use horizon_nanite::gpu::NONE;

/// Entries between two changes that are written again with them. 1 KiB costs less than another write.
const GAP: u32 = 256;

#[derive(Default)]
pub struct Table {
    /// What the buffer holds once [`write`](Self::write) has been called. It is [`NONE`] behind the end.
    entries: Vec<u32>,
    changed: Vec<u32>,
}

impl Table {
    pub fn set(&mut self, page: u32, address: u32) {
        let at = page as usize;
        if at >= self.entries.len() {
            self.entries.resize(at + 1, NONE);
        }
        self.entries[at] = address;
        self.changed.push(page);
    }

    /// Hands over what has changed. It has to be called before anything is submitted that reads the changes.
    pub fn write(&mut self, gpu: &Gpu, buffer: &horizon_gpu::Buffer) {
        for run in self.runs() {
            super::write_items(gpu, buffer, run.start, &self.entries[run.start as usize..run.end as usize]);
        }
    }

    fn runs(&mut self) -> Vec<std::ops::Range<u32>> {
        self.changed.sort_unstable();
        let mut runs: Vec<std::ops::Range<u32>> = vec![];
        for page in self.changed.drain(..) {
            match runs.last_mut() {
                Some(run) if page < run.end + GAP => run.end = run.end.max(page + 1),
                _ => runs.push(page..page + 1),
            }
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_that_lie_together_go_together() {
        let mut table = Table::default();
        for (page, address) in [(5000, 1), (12, 2), (10, 3), (200, 4), (12, 5)] {
            table.set(page, address);
        }
        assert_eq!(table.runs(), [10..201, 5000..5001]);
        assert_eq!((table.entries[10], table.entries[11], table.entries[12], table.entries[200]), (3, NONE, 5, 4));
        assert!(table.runs().is_empty(), "each change goes once");
    }
}

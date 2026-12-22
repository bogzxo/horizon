use std::sync::{Arc, Mutex, PoisonError};

use horizon_nanite::MeshAsset;
use horizon_nanite::format::hash_matches;
use horizon_nanite::gpu::PAGE_BYTES;

use super::residency::{Fault, MAX_READS, Read};
use crate::PageJobs;

/// 128 KiB that go from the reader to a worker, back, and into a buffer of the GPU.
pub type Block = Box<[u8]>;

/// The end of a read.
pub struct Arrival {
    pub page: u32,
    pub ticket: u64,
    pub block: Block,
    pub fault: Option<Fault>,
}

/// Reads pages on the workers, with blocks that are used over and over.
pub struct Reader {
    inbox: Arc<Mutex<Vec<Arrival>>>,
    blocks: Vec<Block>,
}

impl Default for Reader {
    fn default() -> Self {
        Self { inbox: Arc::new(Mutex::new(Vec::with_capacity(MAX_READS))), blocks: Vec::with_capacity(MAX_READS) }
    }
}

impl Reader {
    pub fn start(&mut self, jobs: &dyn PageJobs, asset: &Arc<dyn MeshAsset>, read: Read) {
        let block = self.blocks.pop().unwrap_or_else(|| vec![0; PAGE_BYTES].into());
        let asset = asset.clone();
        let running = Running { inbox: self.inbox.clone(), read, block, fault: Some(Fault::Unreadable) };
        jobs.start(Box::new(move || {
            // Moves the whole value in. A closure takes single fields otherwise, and those don't report.
            let mut running = running;
            if asset.read_page(read.local, &mut running.block).is_ok() {
                let whole = hash_matches(&asset.pages()[read.local as usize], &running.block);
                running.fault = (!whole).then_some(Fault::Damaged);
            }
        }));
    }

    /// Takes what has arrived, in any order.
    pub fn arrived(&mut self, into: &mut Vec<Arrival>) {
        into.append(&mut self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Takes a block back.
    pub fn recycle(&mut self, block: Block) {
        self.blocks.push(block);
    }
}

/// Reports back when it is dropped, so a read that panicked and a job that was never run count as failed
/// ones, and not as reads that go on for ever.
struct Running {
    inbox: Arc<Mutex<Vec<Arrival>>>,
    read: Read,
    block: Block,
    fault: Option<Fault>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let arrival = Arrival {
            page: self.read.page,
            ticket: self.read.ticket,
            block: std::mem::take(&mut self.block),
            fault: self.fault,
        };
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner).push(arrival);
    }
}

#[cfg(test)]
mod tests {
    use horizon_nanite::fixtures::three_levels;

    use super::*;

    #[test]
    fn a_read_brings_its_page_or_says_why_not() {
        struct Now;
        impl PageJobs for Now {
            fn start(&self, job: Box<dyn FnOnce() + Send>) {
                job();
            }
        }
        let whole = three_levels();
        let mut broken = whole.clone();
        broken.pages[1].digest[0] ^= 1;
        for (mesh, fault) in [(whole.clone(), None), (broken, Some(Fault::Damaged))] {
            let mut reader = Reader::default();
            let asset: Arc<dyn MeshAsset> = Arc::new(mesh);
            reader.start(&Now, &asset, Read { page: 9, mesh: 0, local: 1, ticket: 4 });
            let mut arrived = vec![];
            reader.arrived(&mut arrived);
            let [arrival] = &arrived[..] else { panic!("one read") };
            assert_eq!(arrival.fault, fault);
            assert_eq!(arrival.block[..4], whole.page_words(1)[0].to_le_bytes());
        }
    }

    #[test]
    fn a_job_that_never_runs_is_a_read_that_failed() {
        struct Nobody;
        impl PageJobs for Nobody {
            fn start(&self, _job: Box<dyn FnOnce() + Send>) {}
        }
        let mut reader = Reader::default();
        let asset: Arc<dyn MeshAsset> = Arc::new(three_levels());
        reader.start(&Nobody, &asset, Read { page: 9, mesh: 0, local: 1, ticket: 4 });
        let mut arrived = vec![];
        reader.arrived(&mut arrived);
        let [arrival] = &arrived[..] else { panic!("one read") };
        assert_eq!((arrival.page, arrival.ticket, arrival.fault), (9, 4, Some(Fault::Unreadable)));
        assert_eq!(arrival.block.len(), PAGE_BYTES);
    }
}

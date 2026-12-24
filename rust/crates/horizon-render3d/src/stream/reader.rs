use std::io;
use std::sync::{Arc, Mutex, PoisonError};

use horizon_nanite::{Landing, MeshAsset};
use horizon_nanite::format::page_is_sound;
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
        if asset.is_remote() {
            return asset.clone().fetch_page(read.local, Box::new(Remote { running, asset }));
        }
        jobs.start(Box::new(move || {
            // Moves the whole value in. A closure takes single fields otherwise, and those don't report.
            let mut running = running;
            running.fault = match asset.read_page(read.local, &mut running.block) {
                Ok(()) if page_is_sound(&*asset, read.local, &running.block) => None,
                Ok(()) => Some(Fault::Damaged),
                Err(_) => Some(Fault::Unreadable),
            };
            // The file may be cooked again from its source, which takes as long as a cook does.
            if running.fault.is_some() && asset.mend_page(read.local, &mut running.block) {
                running.fault = None;
            }
        }));
    }

    /// Takes what has arrived, in any order.
    pub fn arrived(&mut self, into: &mut Vec<Arrival>) {
        into.append(&mut self.inbox.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Bytes of the blocks nobody reads into now.
    pub fn held(&self) -> u64 {
        (self.blocks.len() * PAGE_BYTES) as u64
    }

    /// Takes a block back. More of them than are read into at once in an ordinary frame are only needed for a start.
    pub fn recycle(&mut self, block: Block) {
        if self.blocks.len() < MAX_READS {
            self.blocks.push(block);
        }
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

/// A page on its way over the network.
struct Remote {
    running: Running,
    asset: Arc<dyn MeshAsset>,
}

impl Landing for Remote {
    fn block(&mut self) -> &mut [u8] {
        &mut self.running.block
    }

    fn landed(mut self: Box<Self>, read: io::Result<()>) -> bool {
        // The file is whole where it came from, so a page that was damaged on its way is worth another try later.
        let sound = read.is_ok() && page_is_sound(&*self.asset, self.running.read.local, &self.running.block);
        if sound {
            self.running.fault = None;
        }
        sound
    }
}

#[cfg(test)]
mod tests {
    use horizon_nanite::fixtures::three_levels;
    use horizon_nanite::gpu::{GpuBvhNode, GpuClusterHeader, HMeshHeader, HMeshPage};
    use horizon_nanite::{Coarsest, NaniteMesh, PageSource};

    use super::*;

    struct Now;
    impl PageJobs for Now {
        fn start(&self, job: Box<dyn FnOnce() + Send>) {
            job();
        }
    }

    /// The mesh with a page that can't be read or has a wrong hash, and with another way to it or none.
    struct Mended(NaniteMesh, Fault, bool);
    impl PageSource for Mended {
        fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
            self.0.read_page(page, into)?;
            into[100] ^= 1;
            if self.1 == Fault::Damaged { Ok(()) } else { Err(io::ErrorKind::NotFound.into()) }
        }
        fn mend_page(&self, page: u32, into: &mut [u8]) -> bool {
            self.2 && self.0.read_page(page, into).is_ok()
        }
    }
    impl MeshAsset for Mended {
        fn header(&self) -> &HMeshHeader {
            self.0.header()
        }
        fn clusters(&self) -> &[GpuClusterHeader] {
            self.0.clusters()
        }
        fn bvh(&self) -> &[GpuBvhNode] {
            self.0.bvh()
        }
        fn pages(&self) -> &[HMeshPage] {
            self.0.pages()
        }
        fn page_parents(&self) -> &[u32] {
            self.0.page_parents()
        }
        fn coarsest(&self) -> Option<Coarsest<'_>> {
            self.0.coarsest()
        }
    }

    #[test]
    fn a_page_with_a_fault_is_mended_if_its_mesh_knows_how() {
        let whole = three_levels();
        for fault in [Fault::Damaged, Fault::Unreadable] {
            for mends in [false, true] {
                let mut reader = Reader::default();
                let asset: Arc<dyn MeshAsset> = Arc::new(Mended(whole.clone(), fault, mends));
                reader.start(&Now, &asset, Read { page: 9, mesh: 0, local: 1, ticket: 4 });
                let mut arrived = vec![];
                reader.arrived(&mut arrived);
                let [arrival] = &arrived[..] else { panic!("one read") };
                assert_eq!(arrival.fault, (!mends).then_some(fault));
                assert_eq!(page_is_sound(&*asset, 1, &arrival.block), mends);
            }
        }
    }

    #[test]
    fn a_read_brings_its_page_or_says_why_not() {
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

    /// Keeps what was asked for until somebody answers.
    struct Far(NaniteMesh, Mutex<Vec<(u32, Box<dyn Landing>)>>);
    impl PageSource for Far {
        fn read_page(&self, _: u32, _: &mut [u8]) -> io::Result<()> {
            panic!("nobody can wait for it")
        }
        fn is_remote(&self) -> bool {
            true
        }
        fn fetch_page(&self, page: u32, into: Box<dyn Landing>) {
            self.1.lock().unwrap().push((page, into));
        }
    }
    impl MeshAsset for Far {
        fn header(&self) -> &HMeshHeader {
            self.0.header()
        }
        fn clusters(&self) -> &[GpuClusterHeader] {
            self.0.clusters()
        }
        fn bvh(&self) -> &[GpuBvhNode] {
            self.0.bvh()
        }
        fn pages(&self) -> &[HMeshPage] {
            self.0.pages()
        }
        fn page_parents(&self) -> &[u32] {
            self.0.page_parents()
        }
        fn coarsest(&self) -> Option<Coarsest<'_>> {
            self.0.coarsest()
        }
    }

    #[test]
    fn a_page_from_the_network_arrives_later_and_is_asked_for_again_if_it_does_not() {
        let far = Arc::new(Far(three_levels(), Mutex::default()));
        let asset: Arc<dyn MeshAsset> = far.clone();
        let (mut reader, mut arrived) = (Reader::default(), vec![]);
        for ticket in 0..4 {
            reader.start(&Now, &asset, Read { page: 9, mesh: 0, local: 1, ticket });
        }
        reader.arrived(&mut arrived);
        assert!(arrived.is_empty());
        let mut asked = std::mem::take(&mut *far.1.lock().unwrap()).into_iter();
        let mut next = || {
            let (page, mut into) = asked.next().unwrap();
            far.0.read_page(page, into.block()).unwrap();
            into
        };
        assert!(next().landed(Ok(())));
        let mut damaged = next();
        damaged.block()[100] ^= 1;
        assert!(!damaged.landed(Ok(())), "whoever fetched it has to know that it was no good");
        assert!(!next().landed(Err(io::ErrorKind::ConnectionReset.into())));
        // Nobody will answer this one.
        drop(next());
        reader.arrived(&mut arrived);
        let faults: Vec<_> = arrived.iter().map(|arrival| (arrival.ticket, arrival.fault)).collect();
        // None of them counts as damaged, or it would never be asked for again.
        let later = Some(Fault::Unreadable);
        assert_eq!(faults, [(0, None), (1, later), (2, later), (3, later)]);
        assert!(page_is_sound(&*asset, 1, &arrived[0].block));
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

//! Meshes whose pages stay in a file until they are needed (plan section 4.7).

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::format::{self, HEADER_BYTES, Tables, hash_matches};
use crate::gpu::{GpuBvhNode, GpuClusterHeader, HMeshHeader, HMeshPage, PAGE_BYTES};
use crate::{CollisionMesh, CookedSlot, HMeshError, MeshAsset, PageSource, ROOT_ERROR, SdfVolume};

/// Bytes that can be read from any place, by several threads at once: a file, an entry of a pack, or HTTP
/// ranges on the web.
pub trait ByteRange: Send + Sync {
    fn size(&self) -> u64;
    /// Fills `into` from `at` on, or fails.
    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()>;
}

/// A file, or a part of one.
pub struct FileRange {
    file: Mutex<File>,
    start: u64,
    size: u64,
}

impl FileRange {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { file: Mutex::new(file), start: 0, size })
    }

    /// The `size` bytes from `start` on, for a mesh inside a larger file.
    pub fn part(file: File, start: u64, size: u64) -> io::Result<Self> {
        let all = file.metadata()?.len();
        if start.checked_add(size).is_none_or(|end| end > all) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(Self { file: Mutex::new(file), start, size })
    }
}

impl ByteRange for FileRange {
    fn size(&self) -> u64 {
        self.size
    }
    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        if at.checked_add(into.len() as u64).is_none_or(|end| end > self.size) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // Every read seeks first, so a reader that panicked left nothing behind that matters.
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(self.start + at))?;
        file.read_exact(into)
    }
}

/// The pages the picture can't do without: page 0, and every other page with a cluster nothing coarser
/// stands in for. They are loaded first and never thrown out.
pub fn root_pages(asset: &dyn MeshAsset) -> Vec<u32> {
    let clusters = asset.clusters();
    let holds_a_root = |page: &HMeshPage| {
        clusters
            .iter()
            .skip(page.first_cluster as usize)
            .take(page.cluster_count as usize)
            .any(|c| c.parent_error >= ROOT_ERROR)
    };
    let mut wanted: Vec<bool> =
        asset.pages().iter().enumerate().map(|(i, page)| i == 0 || holds_a_root(page)).collect();
    // A page is no use without those it depends on, and they come before it.
    for page in (0..wanted.len()).rev().filter(|p| asset.pages()[*p].parent_count > 0) {
        if wanted[page] {
            asset.page_parents()[format::parents_of(&asset.pages()[page])]
                .iter()
                .for_each(|p| wanted[*p as usize] = true);
        }
    }
    (0u32..).zip(wanted).filter(|(_, wanted)| *wanted).map(|(page, _)| page).collect()
}

/// A cooked mesh that keeps its tables and its coarsest level in memory and reads every other page when it
/// is asked for. From then on a slow or missing disk costs detail and nothing else.
pub struct StreamedMesh {
    tables: Tables,
    /// [`root_pages`], in rising order.
    roots: Vec<(u32, Box<[u8]>)>,
    bytes: RwLock<Arc<dyn ByteRange>>,
    mender: Option<Box<Mend>>,
    /// Whether that was tried, and held while somebody does.
    mended: Mutex<bool>,
}

/// Makes the file of a mesh again.
type Mend = dyn Fn() -> Option<Box<dyn ByteRange>> + Send + Sync;

impl StreamedMesh {
    /// Reads the tables and the coarsest level. That can take a while, so call it on a worker.
    pub fn open(path: &Path) -> Result<Self, HMeshError> {
        Self::new(Box::new(FileRange::open(path)?))
    }

    pub fn new(bytes: Box<dyn ByteRange>) -> Result<Self, HMeshError> {
        let size = bytes.size();
        let mut head = vec![0; size.min(HEADER_BYTES as u64) as usize];
        bytes.read_at(0, &mut head)?;
        // The header's sizes add up to the size of the file, so this is never more than there is to read.
        let tables = format::read_header(&head, size)?.pages_offset;
        head.resize(usize::try_from(tables).map_err(|_| HMeshError::Truncated { section: "tables" })?, 0);
        bytes.read_at(0, &mut head)?;
        let tables = format::read_tables(&head, size)?;
        let bytes = RwLock::new(Arc::from(bytes));
        let mut mesh = Self { tables, roots: vec![], bytes, mender: None, mended: Mutex::new(false) };
        for page in root_pages(&mesh) {
            let mut block = vec![0; PAGE_BYTES].into_boxed_slice();
            mesh.read_page(page, &mut block)?;
            if !hash_matches(&mesh.tables.pages[page as usize], &block) {
                return Err(HMeshError::PageHash { page });
            }
            mesh.roots.push((page, block));
        }
        Ok(mesh)
    }

    /// Asks `mend` for another file with the same mesh when a page turns out to be damaged. That happens once at most.
    pub fn with_mender(mut self, mend: impl Fn() -> Option<Box<dyn ByteRange>> + Send + Sync + 'static) -> Self {
        self.mender = Some(Box::new(mend));
        self
    }

    fn bytes(&self) -> Arc<dyn ByteRange> {
        self.bytes.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn collision(&self) -> &CollisionMesh {
        &self.tables.collision
    }
    pub fn sdf(&self) -> &SdfVolume {
        &self.tables.sdf
    }
    pub fn slots(&self) -> &[CookedSlot] {
        &self.tables.slots
    }
    /// File name of the source, for messages.
    pub fn source(&self) -> &str {
        &self.tables.source
    }
}

impl PageSource for StreamedMesh {
    fn read_page(&self, page: u32, into: &mut [u8]) -> io::Result<()> {
        let record = self.tables.pages.get(page as usize).filter(|_| into.len() == PAGE_BYTES);
        let Some(record) = record else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("no page {page} of {} bytes", into.len())));
        };
        if let Ok(kept) = self.roots.binary_search_by_key(&page, |(page, _)| *page) {
            into.copy_from_slice(&self.roots[kept].1);
            return Ok(());
        }
        self.bytes().read_at(record.offset, into)
    }

    fn mend_page(&self, page: u32, into: &mut [u8]) -> bool {
        let Some(mender) = &self.mender else { return false };
        let mut mended = self.mended.lock().unwrap_or_else(PoisonError::into_inner);
        let mut is_whole =
            || self.read_page(page, into).is_ok() && hash_matches(&self.tables.pages[page as usize], into);
        // Several pages can be damaged, and the first of them that was read has mended them all.
        if is_whole() {
            return true;
        }
        if std::mem::replace(&mut *mended, true) {
            return false;
        }
        let Some(bytes) = mender() else { return false };
        *self.bytes.write().unwrap_or_else(PoisonError::into_inner) = Arc::from(bytes);
        is_whole()
    }
}

impl MeshAsset for StreamedMesh {
    fn header(&self) -> &HMeshHeader {
        &self.tables.header
    }
    fn clusters(&self) -> &[GpuClusterHeader] {
        &self.tables.clusters
    }
    fn bvh(&self) -> &[GpuBvhNode] {
        &self.tables.bvh
    }
    fn pages(&self) -> &[HMeshPage] {
        &self.tables.pages
    }
    fn page_parents(&self) -> &[u32] {
        &self.tables.page_parents
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::NaniteMesh;
    use crate::fixtures::three_levels;
    use crate::format::tests::file;

    struct Disk {
        bytes: Vec<u8>,
        gone: Arc<AtomicBool>,
    }
    impl ByteRange for Disk {
        fn size(&self) -> u64 {
            self.bytes.len() as u64
        }
        fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
            if self.gone.load(Ordering::Relaxed) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            into.copy_from_slice(&self.bytes[at as usize..][..into.len()]);
            Ok(())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_file_streams_the_same_pages_as_the_mesh_in_memory() {
        let bytes = file();
        let whole = NaniteMesh::read(&bytes).unwrap();
        let path = std::env::temp_dir().join(format!("horizon-page-test-{}.hmesh", std::process::id()));
        // In front of the mesh is something else, as in a pack.
        std::fs::write(&path, [&b"0123456"[..], &bytes].concat()).unwrap();
        let part = FileRange::part(File::open(&path).unwrap(), 7, bytes.len() as u64).unwrap();
        let too_long = FileRange::part(File::open(&path).unwrap(), 8, bytes.len() as u64);
        let not_a_mesh = StreamedMesh::open(&path);
        let mesh = StreamedMesh::new(Box::new(part)).unwrap();
        let mut buffers = [vec![1; PAGE_BYTES], vec![2; PAGE_BYTES]];
        for page in 0..4 {
            mesh.read_page(page, &mut buffers[0]).unwrap();
            whole.read_page(page, &mut buffers[1]).unwrap();
            assert!(buffers[0] == buffers[1], "page {page}");
        }
        assert!(mesh.read_page(4, &mut buffers[0]).is_err());
        assert!(mesh.read_page(0, &mut buffers[0][1..]).is_err());
        drop(mesh);
        std::fs::remove_file(&path).unwrap();
        assert!(too_long.is_err());
        assert!(matches!(not_a_mesh, Err(HMeshError::Magic)));
    }

    #[test]
    fn the_coarse_level_outlives_the_disk() {
        let gone = Arc::new(AtomicBool::new(false));
        let mesh = StreamedMesh::new(Box::new(Disk { bytes: file(), gone: gone.clone() })).unwrap();
        gone.store(true, Ordering::Relaxed);
        let mut block = vec![0; PAGE_BYTES];
        mesh.read_page(0, &mut block).unwrap();
        assert!(hash_matches(&mesh.pages()[0], &block));
        assert!(mesh.read_page(1, &mut block).is_err());
    }

    #[test]
    fn a_mesh_without_its_coarse_level_does_not_open() {
        let mut bytes = file();
        let at = NaniteMesh::read(&bytes).unwrap().header.pages_offset as usize;
        bytes[at] ^= 1;
        let disk = |bytes| Box::new(Disk { bytes, gone: Arc::default() });
        assert!(matches!(StreamedMesh::new(disk(bytes)), Err(HMeshError::PageHash { page: 0 })));
        // Damage in a finer page is found when that page is wanted.
        let mut bytes = file();
        bytes[at + PAGE_BYTES * 2] ^= 1;
        assert!(StreamedMesh::new(disk(bytes)).is_ok());
    }

    #[test]
    fn damaged_pages_come_from_a_file_that_is_made_again() {
        let mut bytes = file();
        let at = NaniteMesh::read(&bytes).unwrap().header.pages_offset as usize;
        (bytes[at + PAGE_BYTES * 2], bytes[at + PAGE_BYTES * 3]) =
            (!bytes[at + PAGE_BYTES * 2], !bytes[at + PAGE_BYTES * 3]);
        let disk = |bytes| Box::new(Disk { bytes, gone: Arc::default() });
        let made = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut block = vec![0; PAGE_BYTES];
        for (again, mends) in [(file(), true), (bytes.clone(), false)] {
            made.store(0, Ordering::Relaxed);
            let count = made.clone();
            let mesh = StreamedMesh::new(disk(bytes.clone())).unwrap().with_mender(move || {
                count.fetch_add(1, Ordering::Relaxed);
                Some(Box::new(Disk { bytes: again.clone(), gone: Arc::default() }))
            });
            for page in [2, 3] {
                mesh.read_page(page, &mut block).unwrap();
                // The first one has mended the other.
                assert_eq!(hash_matches(&mesh.pages()[page as usize], &block), mends && page == 3);
                assert_eq!(mesh.mend_page(page, &mut block), mends);
                assert_eq!(hash_matches(&mesh.pages()[page as usize], &block), mends);
            }
            assert_eq!(made.load(Ordering::Relaxed), 1);
        }
        assert!(!StreamedMesh::new(disk(bytes)).unwrap().mend_page(2, &mut block), "nobody knows how");
    }

    #[test]
    fn pages_with_roots_and_what_they_need_are_root_pages() {
        let mut mesh = three_levels();
        assert_eq!(root_pages(&mesh), [0]);
        mesh.clusters[12].parent_error = ROOT_ERROR;
        assert_eq!(root_pages(&mesh), [0, 1, 3]);
    }
}

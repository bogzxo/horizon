//! Meshes whose pages stay in a file until they are needed (plan section 4.7).

use std::io;
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use horizon_mesh3d::rig::Rig;

use crate::format::{self, HEADER_BYTES, Tables, page_is_sound};
use crate::gpu::{GpuBvhNode, GpuClusterHeader, HMeshHeader, HMeshPage, PAGE_BYTES};
use crate::payload::words_of;
use crate::shared_file::SharedFile;
use crate::{Coarsest, CollisionMesh, CookedSlot, HMeshError, Landing, MeshAsset, PageSource, ROOT_ERROR, SdfVolume};

/// Bytes that can be read from any place, by several threads at once: a file, an entry of a pack, or HTTP
/// ranges on the web.
pub trait ByteRange: Send + Sync {
    fn size(&self) -> u64;
    /// Fills `into` from `at` on, or fails.
    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()>;

    /// Whether only [`fetch_at`](Self::fetch_at) gets at all of them, see [`PageSource::is_remote`].
    fn is_remote(&self) -> bool {
        false
    }

    /// Begins to read from `at` on and returns at once.
    fn fetch_at(&self, _at: u64, into: Box<dyn Landing>) {
        into.landed(Err(io::ErrorKind::Unsupported.into()));
    }
}

/// A file, or a part of one. It holds no file open between two reads, see [`SharedFile`].
pub struct FileRange {
    file: Arc<SharedFile>,
    start: u64,
    size: u64,
}

impl FileRange {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = SharedFile::new(path);
        let size = file.size()?;
        Ok(Self { file, start: 0, size })
    }

    /// The `size` bytes from `start` on, for a mesh inside a larger file.
    pub fn part(file: &Arc<SharedFile>, start: u64, size: u64) -> io::Result<Self> {
        let all = file.size()?;
        if start.checked_add(size).is_none_or(|end| end > all) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(Self { file: file.clone(), start, size })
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
        self.file.read_at(self.start + at, into)
    }
}

/// Nothing coarser stands in for this cluster.
pub fn is_root(cluster: &GpuClusterHeader) -> bool {
    cluster.parent_error >= ROOT_ERROR
}

/// The page that holds all of the coarsest level, and the words of it from its first cluster to the end of its last.
/// `None` if the level is spread over several pages.
pub(crate) fn coarsest_span(clusters: &[GpuClusterHeader]) -> Option<(u32, Range<usize>)> {
    let mut roots = clusters.iter().filter(|cluster| is_root(cluster));
    let span = |cluster: &GpuClusterHeader| {
        let start = cluster.data_offset as usize;
        start..start + words_of(cluster)
    };
    let first = roots.next()?;
    let whole = roots.try_fold(span(first), |all, cluster| {
        let own = span(cluster);
        (cluster.page == first.page).then(|| all.start.min(own.start)..all.end.max(own.end))
    })?;
    Some((first.page, whole))
}

/// The pages the picture can't do without when [`MeshAsset::coarsest`] has nothing: page 0, and every other page with
/// a cluster nothing coarser stands in for. They are loaded first and never thrown out.
pub fn root_pages(asset: &dyn MeshAsset) -> Vec<u32> {
    let clusters = asset.clusters();
    let holds_a_root = |page: &HMeshPage| {
        clusters.iter().skip(page.first_cluster as usize).take(page.cluster_count as usize).any(is_root)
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
    /// The coarsest level and where it starts in its page, if it lies in one.
    coarsest: Option<(u32, Box<[u32]>)>,
    /// Otherwise [`root_pages`], in rising order.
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
        let mut mesh = Self { tables, coarsest: None, roots: vec![], bytes, mender: None, mended: Mutex::new(false) };
        if let Some((page, span)) = coarsest_span(&mesh.tables.clusters) {
            let block = mesh.sound_page(page)?;
            // The tables were checked, so all of it lies inside the page.
            let words = block.as_chunks::<4>().0[span.clone()].iter().map(|word| u32::from_le_bytes(*word)).collect();
            mesh.coarsest = Some((span.start as u32, words));
        } else {
            for page in root_pages(&mesh) {
                let block = mesh.sound_page(page)?;
                mesh.roots.push((page, block));
            }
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

    fn sound_page(&self, page: u32) -> Result<Box<[u8]>, HMeshError> {
        let mut block = vec![0; PAGE_BYTES].into_boxed_slice();
        self.read_page(page, &mut block)?;
        if page_is_sound(self, page, &block) { Ok(block) } else { Err(HMeshError::PageHash { page }) }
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
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("page {page} of {} bytes not found", into.len())));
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
            || self.read_page(page, into).is_ok() && page_is_sound(self, page, into);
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

    fn is_remote(&self) -> bool {
        self.bytes().is_remote()
    }

    fn fetch_page(&self, page: u32, mut into: Box<dyn Landing>) {
        let kept = self.roots.iter().any(|(root, _)| *root == page);
        match self.tables.pages.get(page as usize) {
            Some(record) if !kept && into.block().len() == PAGE_BYTES => self.bytes().fetch_at(record.offset, into),
            _ => {
                let read = self.read_page(page, into.block());
                into.landed(read);
            }
        }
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
    fn rig(&self) -> Option<&Arc<Rig>> {
        self.tables.rig.as_ref()
    }
    fn coarsest(&self) -> Option<Coarsest<'_>> {
        self.coarsest.as_ref().map(|(start, words)| Coarsest { start: *start, words })
    }
}

#[cfg(test)]
mod tests {
    use crate::format::hash_matches;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::NaniteMesh;
    use crate::fixtures::{roots_on_two_pages, three_levels};
    use crate::format::coarsest_is_sound;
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
        let part = FileRange::part(&SharedFile::new(&path), 7, bytes.len() as u64).unwrap();
        let too_long = FileRange::part(&SharedFile::new(&path), 8, bytes.len() as u64);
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

    /// In a program of its own, since the limit counts for all tests.
    #[cfg(unix)]
    #[test]
    fn more_meshes_than_the_system_allows_open_files_are_read() {
        const CHILD: &str = "HORIZON_TEST_MANY_MESHES";
        if std::env::var_os(CHILD).is_none() {
            let name = "page::tests::more_meshes_than_the_system_allows_open_files_are_read";
            let mut child = std::process::Command::new("sh");
            child.args(["-c", "ulimit -n 200 && exec \"$0\" \"$@\""]).arg(std::env::current_exe().unwrap());
            let run = child.args([name, "--exact", "--nocapture"]).env(CHILD, "1").output().unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&run.stderr));
            return;
        }
        let folder = std::env::temp_dir().join(format!("horizon-many-meshes-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let bytes = file();
        let open = |number: u32| {
            let path = folder.join(number.to_string());
            std::fs::write(&path, &bytes).unwrap();
            StreamedMesh::open(&path).unwrap()
        };
        let meshes: Vec<_> = (0..300).map(open).collect();
        for _ in 0..2 {
            for mesh in &meshes {
                (0..mesh.pages().len() as u32).for_each(|page| assert!(mesh.sound_page(page).is_ok()));
            }
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_coarse_level_outlives_the_disk() {
        let gone = Arc::new(AtomicBool::new(false));
        let mesh = StreamedMesh::new(Box::new(Disk { bytes: file(), gone: gone.clone() })).unwrap();
        gone.store(true, Ordering::Relaxed);
        let coarsest = mesh.coarsest().unwrap();
        assert!(coarsest_is_sound(&mesh, coarsest));
        assert_eq!(Some(coarsest), three_levels().coarsest());
        assert!(mesh.read_page(0, &mut vec![0; PAGE_BYTES]).is_err(), "only the level itself is kept, not its page");
    }

    /// Has only what was fetched, and says what it hasn't.
    struct Fetched {
        whole: Vec<u8>,
        here: Arc<Mutex<Vec<Range<usize>>>>,
        wanted: Arc<Mutex<Range<usize>>>,
    }
    impl ByteRange for Fetched {
        fn size(&self) -> u64 {
            self.whole.len() as u64
        }
        fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
            let range = at as usize..at as usize + into.len();
            if !self.here.lock().unwrap().iter().any(|here| here.start <= range.start && here.end >= range.end) {
                *self.wanted.lock().unwrap() = range;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            into.copy_from_slice(&self.whole[range]);
            Ok(())
        }
        fn is_remote(&self) -> bool {
            true
        }
        fn fetch_at(&self, at: u64, mut into: Box<dyn Landing>) {
            let size = into.block().len();
            into.block().copy_from_slice(&self.whole[at as usize..][..size]);
            into.landed(Ok(()));
        }
    }

    struct Lands(Vec<u8>, std::sync::mpsc::Sender<(Vec<u8>, bool)>);
    impl Landing for Lands {
        fn block(&mut self) -> &mut [u8] {
            &mut self.0
        }
        fn landed(self: Box<Self>, read: io::Result<()>) -> bool {
            let sound = read.is_ok();
            self.1.send((self.0, sound)).unwrap();
            sound
        }
    }

    /// What a browser does: it opens the mesh again and again, and fetches in between what was missing.
    #[test]
    fn a_mesh_opens_from_parts_that_come_one_after_the_other() {
        for whole in [three_levels(), roots_on_two_pages()] {
            let mut bytes = vec![];
            whole.write(&mut bytes).unwrap();
            let (here, wanted) = (Arc::<Mutex<Vec<_>>>::default(), Arc::<Mutex<_>>::default());
            let mut fetched = 0;
            let mesh = loop {
                let source = Fetched { whole: bytes.clone(), here: here.clone(), wanted: wanted.clone() };
                match StreamedMesh::new(Box::new(source)) {
                    Ok(mesh) => break mesh,
                    Err(HMeshError::Io(why)) if why.kind() == io::ErrorKind::WouldBlock => {
                        let range = std::mem::take(&mut *wanted.lock().unwrap());
                        fetched += range.len();
                        here.lock().unwrap().push(range);
                    }
                    Err(other) => panic!("{other}"),
                }
            };
            assert!(mesh.is_remote() && fetched < bytes.len(), "{fetched} of {} bytes", bytes.len());
            here.lock().unwrap().clear();
            let (send, came) = std::sync::mpsc::channel();
            for page in 0..mesh.pages().len() as u32 {
                mesh.fetch_page(page, Box::new(Lands(vec![0; PAGE_BYTES], send.clone())));
                let (block, read) = came.recv().unwrap();
                assert!(read && page_is_sound(&mesh, page, &block), "page {page}");
            }
            mesh.fetch_page(99, Box::new(Lands(vec![0; PAGE_BYTES], send.clone())));
            assert!(!came.recv().unwrap().1, "there is no such page");
        }
    }

    #[test]
    fn a_coarse_level_on_two_pages_outlives_the_disk_too() {
        let gone = Arc::new(AtomicBool::new(false));
        let whole = roots_on_two_pages();
        let mut bytes = vec![];
        whole.write(&mut bytes).unwrap();
        let mesh = StreamedMesh::new(Box::new(Disk { bytes, gone: gone.clone() })).unwrap();
        gone.store(true, Ordering::Relaxed);
        assert_eq!((whole.coarsest(), mesh.coarsest()), (None, None));
        let mut block = vec![0; PAGE_BYTES];
        for page in root_pages(&whole) {
            mesh.read_page(page, &mut block).unwrap();
            assert!(page_is_sound(&mesh, page, &block), "page {page}");
        }
        assert!(mesh.read_page(2, &mut block).is_err());
    }

    #[test]
    fn the_coarse_level_is_cut_out_of_its_page() {
        let mesh = three_levels();
        let coarsest = mesh.coarsest().unwrap();
        let words = |at: usize| words_of(&mesh.clusters[at]);
        assert_eq!((coarsest.start, coarsest.words.len()), (0, words(0) + words(1)));
        assert_eq!(coarsest.words, &mesh.page_words(0)[..words(0) + words(1)]);
        assert!(coarsest_is_sound(&mesh, coarsest));
        // Something else may lie in front of it.
        let mut later = mesh.clone();
        later.clusters[0].parent_error = 1.0;
        let coarsest = later.coarsest().unwrap();
        assert_eq!((coarsest.start as usize, coarsest.words.len()), (words(0), words(1)));
        // A triangle that names a vertex or a material that isn't there, and a level that ends too early.
        let mut wrong = mesh.clone();
        wrong.page_data[words(0) - 1] = u32::MAX;
        assert!(!coarsest_is_sound(&wrong, wrong.coarsest().unwrap()));
        let coarsest = mesh.coarsest().unwrap();
        let short = Coarsest { words: &coarsest.words[..coarsest.words.len() - 1], ..coarsest };
        assert!(!coarsest_is_sound(&mesh, short));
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

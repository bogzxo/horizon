//! Stands in for the cook in a browser, where there is no disk and no time to cook. Everything comes over the network, from
//! the files a finished game was published with, and only what is needed of each.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use wasm_bindgen::JsValue;
use wasm_bindgen_futures::{JsFuture, spawn_local};

use super::key::{opened, shipped_look, shipped_mask, shipped_tile};
use super::packed::{PackedIndex, PackedLight, PackedTexture, tell_of_wind};
use super::service::{CookStats, Lanes, Live, locked};
use super::{
    AssetPath, CookFailure, CookedMesh, Keep, Mender, MeshSource, PACKED_INDEX, TextureFile, TextureKind, TextureSource,
};
use crate::components3d::{GroundPaint, LookFile, LookKind};
use crate::content::fetch::{Part, fetch_part};
use crate::core::log_warning;
use crate::physics3d::ShapeStore;
use crate::render3d::gi::nearest_light;
use crate::render3d::nanite::mesh3d::import::ModelOutline;
use crate::render3d::nanite::page::{ByteRange, StreamedMesh};
use crate::render3d::nanite::{CookOptions, HMeshError, Landing};
use crate::render3d::{KeptLight, LightStore};
use crate::terrain::{Heights, read_tile};

/// What comes with the first request for a mesh. The tables of most are in it.
const FIRST: usize = 32 << 10;
/// Milliseconds until a request that failed is made again. Each pause is twice as long as the one before.
const PAUSE: i32 = 250;
const TRIES: u32 = 4;
/// More than the largest mask of a ground has as a picture, or the largest table of colours as text.
const MOST_OF_A_MASK: usize = 256 << 20;

/// What a job promises.
pub(super) type Answer<T> = Pin<Box<dyn Future<Output = Result<T, CookFailure>>>>;

/// The folder on the network, and what lies in it.
pub(super) struct Kitchen {
    root: PathBuf,
    packed: PackedIndex,
    hits: AtomicUsize,
    light: Arc<Light>,
}

/// The finished light that the game was published with.
#[derive(Default)]
struct Light {
    root: PathBuf,
    all: Vec<PackedLight>,
    /// By place in `all`, those that were asked for. `None` for one that is on its way.
    asked: Mutex<HashMap<usize, Option<KeptLight>>>,
}

impl LightStore for LightOfPage {
    /// The answer that has come is given away, because the card has the light then. Whoever asks again has it fetched again,
    /// which is quick from the cache of the browser.
    fn load(&self, name: &[u8]) -> KeptLight {
        let Some(at) = nearest_light(name, self.0.all.iter().map(|light| &light.name[..])) else {
            return KeptLight::Missing;
        };
        let mut asked = locked(&self.0.asked);
        match asked.get(&at) {
            Some(None) => return KeptLight::OnItsWay,
            Some(Some(_)) => return asked.remove(&at).flatten().unwrap_or(KeptLight::Missing),
            None => _ = asked.insert(at, None),
        }
        drop(asked);
        let light = self.0.clone();
        spawn_local(async move {
            let answer = light.fetch(at).await;
            locked(&light.asked).insert(at, Some(answer));
        });
        KeptLight::OnItsWay
    }

    fn save(&self, _: &[u8], _: Vec<u8>) {}

    fn saves(&self) -> bool {
        false
    }
}

struct LightOfPage(Arc<Light>);

impl Light {
    /// Without it the probes make the light themselves, which takes longer and looks the same in the end.
    async fn fetch(&self, at: usize) -> KeptLight {
        let PackedLight { file, size, .. } = &self.all[at];
        let file = self.root.join(file);
        let size = usize::try_from(*size).unwrap_or(0);
        // It may have been damaged on its way.
        for anew in [false, true] {
            match fetch(&file, 0, size, anew).await {
                Ok(part) => {
                    if let Some(light) = opened(part.bytes) {
                        return KeptLight::There(light);
                    }
                }
                Err(why) => {
                    log_warning!("The finished light of the probes didn't come: {why}.");
                    return KeptLight::Missing;
                }
            }
        }
        log_warning!("The baked light in {} is damaged.", file.display());
        KeptLight::Missing
    }
}

/// Holds nothing, because no model is opened here.
pub(super) struct Shelf;
pub(super) struct ShelfUse;

impl ShelfUse {
    pub fn new(_: &Arc<Shelf>) -> Self {
        Self
    }
}

impl Kitchen {
    /// Has nothing. See [`fetch`](Self::fetch).
    pub fn new(root: PathBuf) -> Self {
        Self { root, packed: PackedIndex::default(), hits: AtomicUsize::new(0), light: Arc::default() }
    }

    /// `root` is an address, relative to the page, of the folder with the cooked files.
    pub async fn fetch(root: PathBuf) -> Result<Self, CookFailure> {
        // Nobody knows how long the list is before the first answer.
        let file = root.join(PACKED_INDEX);
        let mut part = fetch(&file, 0, 1 << 20, false).await?;
        if part.whole > part.bytes.len() as u64 {
            let rest = usize::try_from(part.whole).unwrap_or(usize::MAX) - part.bytes.len();
            part.bytes.extend(fetch(&file, part.bytes.len() as u64, rest, false).await?.bytes);
        }
        let packed = PackedIndex::parse(&part.bytes);
        let light = Light { root: root.clone(), all: packed.light().to_vec(), asked: Mutex::default() };
        Ok(Self { packed, light: Arc::new(light), ..Self::new(root) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn changed(&self, _: &AssetPath) {}

    /// A page has nowhere to keep them.
    pub fn shapes(self: &Arc<Self>) -> Option<Arc<dyn ShapeStore>> {
        None
    }

    pub fn light(&self) -> Option<Arc<dyn LightStore>> {
        (!self.light.all.is_empty()).then(|| Arc::new(LightOfPage(self.light.clone())) as Arc<dyn LightStore>)
    }

    pub fn shelf(&self, _: &str) -> Arc<Shelf> {
        Arc::new(Shelf)
    }

    pub fn clean(&self) -> usize {
        0
    }

    pub fn stats(&self) -> CookStats {
        CookStats { hits: self.hits.load(Ordering::Relaxed), ..CookStats::default() }
    }

    pub fn mesh(
        self: &Arc<Self>,
        source: &MeshSource,
        options: &CookOptions,
        _: Keep,
        _: &Arc<Live>,
        _: &Lanes,
    ) -> Answer<CookedMesh> {
        let what = match source {
            MeshSource::File(path) => path.as_str().to_owned(),
            MeshSource::Block(spec) => format!("block of {:?} m", spec.size.to_array()),
            MeshSource::Cut(_) => "block with this cut".into(),
            MeshSource::Pieces(pieces) => pieces.title(),
            MeshSource::Terrain(_) => "terrain section".into(),
            MeshSource::Made(recipe) => recipe.title().into(),
        };
        let Some(packed) = self.packed.mesh(source, options).cloned() else {
            return Box::pin(async { Err(CookFailure::NotPacked { what }) });
        };
        tell_of_wind(source, &packed, options.plant);
        let kitchen = self.clone();
        Box::pin(async move {
            let file = kitchen.root.join(format!("{}.hmesh", packed.mesh));
            let mesh = open(&file).await?;
            kitchen.hits.fetch_add(1, Ordering::Relaxed);
            let (rig_file, events) = (packed.rig_file(), packed.events.clone().into());
            let textures = packed.textures.into_iter().map(|texture| kitchen.texture_file(texture)).collect();
            Ok(CookedMesh { rig_file, events, ..CookedMesh::new(packed.mesh, file, mesh, packed.materials, textures, vec![]) })
        })
    }

    pub fn outline(&self, path: &AssetPath) -> Result<ModelOutline, CookFailure> {
        self.packed.outline(path).ok_or_else(|| CookFailure::NotPacked { what: path.as_str().into() })
    }

    /// Nothing is cooked here.
    pub fn effort(&self, _: &AssetPath) -> f32 {
        1.0
    }

    /// The mask of a ground lies among the cooked files as it is.
    pub fn mask(self: &Arc<Self>, path: &AssetPath, _: &Live) -> Answer<Arc<GroundPaint>> {
        let file = self.root.join(shipped_mask(path));
        Box::pin(async move {
            let part = fetch(&file, 0, MOST_OF_A_MASK, false).await?;
            GroundPaint::read(&part.bytes, glam::Vec2::ONE).map(Arc::new).map_err(|why| failure(&file, why))
        })
    }

    /// The heights of a terrain, tile after tile. One that doesn't come is flat, or a player would fall through all of them.
    pub fn heights(self: &Arc<Self>, folder: &AssetPath, _: &Live) -> Answer<Arc<Heights>> {
        let files: Vec<_> =
            self.packed.tiles(folder).map(|tile| (tile, self.root.join(shipped_tile(folder, tile)))).collect();
        Box::pin(async move {
            let mut heights = Heights::default();
            for (tile, file) in files {
                let part = fetch(&file, 0, MOST_OF_A_MASK, false).await?;
                match read_tile(&part.bytes) {
                    Ok(read) => heights.put_tile(tile, read),
                    Err(why) => crate::core::log_warning!("{} is left flat: {why}.", file.display()),
                }
            }
            Ok(Arc::new(heights))
        })
    }

    /// So do the tables of colours, and the masks with the dirt on a lens.
    pub fn look(self: &Arc<Self>, path: &AssetPath, kind: LookKind, _: &Live) -> Answer<LookFile> {
        let file = self.root.join(shipped_look(path));
        Box::pin(async move {
            let part = fetch(&file, 0, MOST_OF_A_MASK, false).await?;
            LookFile::read(&part.bytes, kind).map_err(|why| failure(&file, why))
        })
    }

    /// Only names it. [`TextureFile::fetch`] brings the levels.
    pub fn texture(self: &Arc<Self>, source: &TextureSource, kind: TextureKind, _: &Arc<Live>) -> Answer<TextureFile> {
        let found = self.packed.texture(source, kind).cloned().map(|texture| self.texture_file(texture));
        self.hits.fetch_add(found.is_some().into(), Ordering::Relaxed);
        let found = found.ok_or_else(|| CookFailure::NotPacked { what: source.title() });
        Box::pin(async { found })
    }

    fn texture_file(&self, texture: PackedTexture) -> TextureFile {
        let PackedTexture { id, name, size, kind } = texture;
        let file = self.root.join(format!("{id}.png"));
        TextureFile { id, name: name.into(), file, size, kind, mender: Mender::default() }
    }
}

fn failure(file: &Path, why: String) -> CookFailure {
    CookFailure::File { path: file.into(), source: Arc::new(io::Error::other(why)) }
}

async fn pause(milliseconds: i32) {
    let wait = js_sys::Promise::new(&mut |done, _| {
        let window = web_sys::window();
        let set = window.map(|w| w.set_timeout_with_callback_and_timeout_and_arguments_0(&done, milliseconds));
        if !matches!(set, Some(Ok(_))) {
            _ = done.call0(&JsValue::NULL);
        }
    });
    _ = JsFuture::from(wait).await;
}

/// One request, whose answer has everything up to the end of the file. `anew` is for bytes that were damaged when they came
/// before, which the browser would bring from its cache again.
async fn ask(file: &Path, from: u64, size: usize, anew: bool) -> Result<Part, String> {
    let part = fetch_part(&file.to_string_lossy(), from, size, anew).await?;
    let expected = part.whole.saturating_sub(from).min(size as u64);
    if part.bytes.len() as u64 != expected {
        return Err(format!("received only {} of {expected} bytes", part.bytes.len()));
    }
    Ok(part)
}

/// Asks a few times, because a connection may fail for a moment. See [`ask`] for `anew`.
pub(super) async fn fetch(file: &Path, from: u64, size: usize, anew: bool) -> Result<Part, CookFailure> {
    let mut tries = 0;
    loop {
        match ask(file, from, size, anew || tries > 0).await {
            Ok(part) => return Ok(part),
            Err(why) if tries + 1 == TRIES => return Err(failure(file, why)),
            Err(_) => pause(PAUSE << tries).await,
        }
        tries += 1;
    }
}

/// Opens a mesh, for which its tables and its coarsest level have to be here. [`StreamedMesh::new`] says itself what it has
/// to read next, and starts again when that has come.
async fn open(file: &Path) -> Result<StreamedMesh, CookFailure> {
    let mut damaged = 0;
    'again: loop {
        let remote = Remote(Arc::new(RemoteFile::new(file, damaged > 0)));
        loop {
            remote.0.fill().await?;
            let source = match StreamedMesh::new(Box::new(remote.clone())) {
                Ok(mesh) => {
                    // Its pages come one by one from now on, and are in the memory of the card.
                    locked(&remote.0.pieces).clear();
                    return Ok(mesh);
                }
                Err(HMeshError::Io(why)) if why.kind() == io::ErrorKind::WouldBlock => continue,
                Err(source) => source,
            };
            // Each of its parts may have been damaged on its way.
            damaged += 1;
            if damaged == TRIES {
                return Err(CookFailure::HMesh { path: file.into(), source: Arc::new(source) });
            }
            continue 'again;
        }
    }
}

struct RemoteFile {
    file: PathBuf,
    size: AtomicU64,
    /// Where each begins, and its bytes.
    pieces: Mutex<Vec<(u64, Vec<u8>)>>,
    /// What somebody wanted to read that wasn't there.
    wanted: Mutex<(u64, usize)>,
    /// Whether its tables were damaged when they came before.
    anew: bool,
    /// Where the pages begin that were damaged when they came last.
    damaged: Mutex<HashSet<u64>>,
}

impl RemoteFile {
    fn new(file: &Path, anew: bool) -> Self {
        Self {
            file: file.into(),
            size: AtomicU64::new(0),
            pieces: Mutex::default(),
            wanted: Mutex::new((0, FIRST)),
            anew,
            damaged: Mutex::default(),
        }
    }

    /// Brings what was wanted last.
    async fn fill(&self) -> Result<(), CookFailure> {
        let (at, size) = *locked(&self.wanted);
        // The tables begin with the header, which is here already.
        let before = locked(&self.pieces).extract_if(.., |(start, _)| *start == at).next();
        let mut bytes = before.map_or(vec![], |(_, bytes)| bytes);
        let rest = size.saturating_sub(bytes.len());
        let part = fetch(&self.file, at + bytes.len() as u64, rest, self.anew).await?;
        self.size.store(part.whole, Ordering::Relaxed);
        bytes.extend(part.bytes);
        locked(&self.pieces).push((at, bytes));
        Ok(())
    }
}

#[derive(Clone)]
struct Remote(Arc<RemoteFile>);

impl ByteRange for Remote {
    fn size(&self) -> u64 {
        self.0.size.load(Ordering::Relaxed)
    }

    fn read_at(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        if at.checked_add(into.len() as u64).is_none_or(|end| end > self.size()) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let pieces = locked(&self.0.pieces);
        let there = pieces.iter().find_map(|(start, bytes)| {
            let from = usize::try_from(at.checked_sub(*start)?).ok()?;
            bytes.get(from..)?.get(..into.len())
        });
        let Some(there) = there else {
            *locked(&self.0.wanted) = (at, into.len());
            return Err(io::ErrorKind::WouldBlock.into());
        };
        into.copy_from_slice(there);
        Ok(())
    }

    fn is_remote(&self) -> bool {
        true
    }

    /// Asks once. The streamer knows when a page is worth another try.
    fn fetch_at(&self, at: u64, mut into: Box<dyn Landing>) {
        let file = self.0.clone();
        spawn_local(async move {
            let block = into.block();
            let anew = locked(&file.damaged).remove(&at);
            let read = match ask(&file.file, at, block.len(), anew).await {
                Ok(part) if part.bytes.len() == block.len() => {
                    block.copy_from_slice(&part.bytes);
                    Ok(())
                }
                Ok(_) => Err(io::ErrorKind::UnexpectedEof.into()),
                Err(why) => Err(io::Error::other(why)),
            };
            if !into.landed(read) {
                locked(&file.damaged).insert(at);
            }
        });
    }
}

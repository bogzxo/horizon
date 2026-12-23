//! Which texture is in which layer of the renderer's eight arrays.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::service::locked;
use super::texture::SIZES;
use super::{CookFailure, CookId, TextureFile};
use crate::core::threading::{WorkItem, WorkScheduler};
use crate::render3d::api::{CookedTexture, TextureFormat3D};

/// Bits of a handle, from the top: it is one at all, linear or sRGB, the size, the layer. 0 is no texture.
const PRESENT: u16 = 1 << 15;
const LAYER_BITS: u32 = 12;
/// Textures in memory on their way to the GPU: this many whatever they take, and more while all of them together
/// stay below [`BYTES_AT_ONCE`]. In BC7 one of 2048 pixels takes 6 MB with its mips, and in plain numbers one of 4096
/// takes 87 MB.
const AT_ONCE: usize = 2;
const MOST_AT_ONCE: usize = 8;
const BYTES_AT_ONCE: u64 = 64 << 20;
/// No further texture is loaded while the renderer has this much before it that it hasn't taken. It takes nothing for
/// ten seconds while its pipelines are made, and a street has more than a gigabyte.
const BYTES_BEFORE_THE_RENDERER: u64 = 128 << 20;

type Loaded = Arc<Mutex<Option<Result<CookedTexture, CookFailure>>>>;

struct Entry {
    file: TextureFile,
    handle: u16,
    users: u32,
    ready: bool,
    failure: Option<CookFailure>,
}

struct Loading {
    id: CookId,
    item: Arc<WorkItem>,
    result: Loaded,
    bytes: u64,
}

/// What a texture takes with all of its mips.
fn bytes(size: u32, bc7: bool) -> u64 {
    u64::from(size).pow(2) * if bc7 { 4 } else { 16 } / 3
}

pub(crate) fn in_memory(texture: &CookedTexture) -> u64 {
    bytes(texture.size, texture.format == TextureFormat3D::Bc7)
}

/// Layers of one array.
#[derive(Default)]
struct Layers {
    /// Layers below this have been used.
    end: u16,
    free: Vec<u16>,
}

/// Gives textures their handles, and loads them in the background.
///
/// [`acquire`](Self::acquire) a texture for each material that uses it and [`release`](Self::release) it for each
/// that no longer does. Call [`collect`](Self::collect) once for every world that goes to the renderer, and write
/// [`handle`](Self::handle) into the materials of that same world.
pub struct TextureSet {
    work: Arc<WorkScheduler>,
    most_layers: u32,
    entries: HashMap<CookId, Entry>,
    /// Four sizes in sRGB, then the same four in linear numbers.
    arrays: [Layers; 8],
    waiting: VecDeque<CookId>,
    loading: Vec<Loading>,
    /// Freed layers, and the frame in which they were.
    freed: VecDeque<(u64, u16)>,
    frame: u64,
    /// Bytes that were handed over and are still in memory.
    held: u64,
    bc7: bool,
}

impl TextureSet {
    /// `most_layers` is the device's `max_texture_array_layers`, 256 where nobody asked for more.
    pub fn new(work: Arc<WorkScheduler>, most_layers: u32) -> Self {
        Self {
            work,
            most_layers: most_layers.min(1 << LAYER_BITS),
            entries: HashMap::new(),
            arrays: Default::default(),
            waiting: VecDeque::new(),
            loading: vec![],
            freed: VecDeque::new(),
            frame: 0,
            held: 0,
            bc7: false,
        }
    }

    /// Loads all textures in BC7, a quarter of the memory. For a device that can read it, and before the first
    /// texture: one array has one format.
    pub fn with_bc7(mut self, on: bool) -> Self {
        assert!(self.entries.is_empty(), "the format is chosen before the first texture");
        self.bc7 = on;
        self
    }

    /// Adds a user of the texture. The first one reserves a layer and starts to load it. When a material changes,
    /// acquire its new textures before the old ones are released, so that those in both stay where they are.
    pub fn acquire(&mut self, texture: &TextureFile) -> Result<(), CookFailure> {
        if let Some(entry) = self.entries.get_mut(&texture.id) {
            entry.users += 1;
            return Ok(());
        }
        let handle = self.reserve(texture)?;
        let entry = Entry { file: texture.clone(), handle, users: 1, ready: false, failure: None };
        self.entries.insert(texture.id, entry);
        self.waiting.push_back(texture.id);
        self.load_next();
        Ok(())
    }

    /// Takes one user away. The layer of a texture without users is free after one whole frame, because the
    /// renderer may still draw the last one.
    pub fn release(&mut self, id: CookId) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        entry.users -= 1;
        if entry.users == 0 {
            self.freed.push_back((self.frame, entry.handle));
            self.entries.remove(&id);
            self.waiting.retain(|waiting| *waiting != id);
        }
    }

    /// What a material holds. 0, which is no texture, until the texture went to the renderer.
    pub fn handle(&self, id: CookId) -> u16 {
        self.entries.get(&id).filter(|entry| entry.ready).map_or(0, |entry| entry.handle)
    }

    /// Why a texture stays 0.
    pub fn failure(&self, id: CookId) -> Option<&CookFailure> {
        self.entries.get(&id)?.failure.as_ref()
    }

    /// Whether some textures are still on their way.
    pub fn is_loading(&self) -> bool {
        !self.waiting.is_empty() || !self.loading.is_empty()
    }

    /// Begins a frame: hands over what was loaded since the last one, for
    /// [`RenderWorld3D::textures`](crate::render3d::api::RenderWorld3D::textures). Returns whether any handle
    /// changed, so that materials have to be written again. `held` is how many bytes of earlier ones the renderer
    /// hasn't taken yet.
    pub fn collect(&mut self, held: u64, into: &mut Vec<(u16, Arc<CookedTexture>)>) -> bool {
        self.frame += 1;
        self.held = held;
        while let Some((_, handle)) = self.freed.pop_front_if(|(frame, _)| *frame + 2 <= self.frame) {
            let layer = handle & ((1 << LAYER_BITS) - 1);
            self.arrays[usize::from((handle & !PRESENT) >> LAYER_BITS)].free.push(layer);
        }
        let mut changed = false;
        let (entries, held) = (&mut self.entries, &mut self.held);
        self.loading.retain(|Loading { id, item, result, .. }| {
            // In this order: a job that has ended has left its result, unless it panicked.
            let ended = !item.is_active();
            let result = match locked(result).take() {
                Some(result) => result,
                None if ended => Err(CookFailure::Stopped),
                None => return true,
            };
            // It may have been released, or released and loaded twice.
            if let Some(entry) = entries.get_mut(id).filter(|entry| !entry.ready) {
                match result {
                    Ok(texture) => {
                        *held += in_memory(&texture);
                        into.push((entry.handle, Arc::new(texture)));
                        (entry.ready, entry.failure, changed) = (true, None, true);
                    }
                    Err(failure) => entry.failure = Some(failure),
                }
            }
            false
        });
        self.load_next();
        changed
    }

    /// Loads everything again, for a renderer that lost its textures together with its device. Handles are 0 in
    /// the meantime and the same as before after that.
    pub fn reload(&mut self) {
        self.waiting.clear();
        for (id, entry) in &mut self.entries {
            (entry.ready, entry.failure) = (false, None);
            self.waiting.push_back(*id);
        }
        self.load_next();
    }

    fn reserve(&mut self, texture: &TextureFile) -> Result<u16, CookFailure> {
        let size = SIZES.iter().position(|size| *size == texture.size);
        let no_room = || CookFailure::NoRoom {
            texture: texture.name.to_string(),
            size: texture.size,
            layers: if size.is_some() { self.most_layers } else { 0 },
        };
        let class = size.ok_or_else(no_room)? + SIZES.len() * usize::from(texture.linear);
        let layers = &mut self.arrays[class];
        let layer = match layers.free.pop() {
            Some(layer) => layer,
            None if u32::from(layers.end) < self.most_layers => {
                layers.end += 1;
                layers.end - 1
            }
            None => return Err(no_room()),
        };
        Ok(PRESENT | (class as u16) << LAYER_BITS | layer)
    }

    fn load_next(&mut self) {
        static LOADS: AtomicU64 = AtomicU64::new(0);
        while self.held < BYTES_BEFORE_THE_RENDERER
            && let Some(id) = self.waiting.front().copied()
        {
            let Some(entry) = self.entries.get(&id) else {
                self.waiting.pop_front();
                continue;
            };
            let bytes = bytes(entry.file.size, self.bc7);
            let coming: u64 = self.loading.iter().map(|loading| loading.bytes).sum();
            let room = self.loading.len() < MOST_AT_ONCE && coming + bytes <= BYTES_AT_ONCE;
            if self.loading.len() >= AT_ONCE && !room {
                return;
            }
            self.waiting.pop_front();
            let (file, result) = (entry.file.clone(), Loaded::default());
            let into = result.clone();
            let title = format!("Loading {}", file.name);
            let bc7 = self.bc7;
            let load = move |_| {
                *locked(&into) = Some(if bc7 { file.load_bc7() } else { file.load() });
                Ok(())
            };
            let key = format!("texture-{}", LOADS.fetch_add(1, Ordering::Relaxed));
            let item = self.work.start(key, title, load, None, false);
            self.loading.push(Loading { id, item, result, bytes });
        }
    }
}

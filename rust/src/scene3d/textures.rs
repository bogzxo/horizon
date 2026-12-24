//! The textures of one scene: which pictures its materials name, and which of them the renderer has.

use std::collections::HashMap;
use std::sync::Arc;

use crate::assets3d::{AssetPath, CookId, CookState, CookTicket, TextureFile, TextureKind, TextureSet, TextureSource};
use crate::core::log_warning;
use crate::render3d::{CookedTexture, TEXTURE_ARRAYS};

use super::meshes::Meshes3D;

/// Layers of an array on every device that can draw a scene. The extraction has no device to ask for more.
const LAYERS: u32 = 256;

/// One use of a texture by a material. Give it back with [`TextureTable::release`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum TextureUse {
    /// Named by a component, a place in `TextureTable::named`.
    Named(u32),
    /// Came with a model.
    File(CookId),
}

/// A texture on a slot of a mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Used {
    pub texture: TextureUse,
    /// What one repeat covers where the mesh has a scale of 1.
    pub metres: f32,
}

/// A picture that a component names. It is cooked first.
struct Named {
    key: (TextureSource, TextureKind),
    ticket: Option<CookTicket>,
    /// What the materials have now.
    current: Option<CookId>,
    /// What replaces it once it is on its way to the renderer.
    next: Option<CookId>,
    /// The file could not be cooked or has no room.
    failed: bool,
    users: u32,
    /// The table's version since which `current` is what it is.
    changed: u32,
}

/// A picture that came with a model.
struct Model {
    file: TextureFile,
    /// Materials with it.
    users: u32,
}

#[derive(Default)]
pub(super) struct TextureTable {
    library: Option<Meshes3D>,
    /// `None` until the renderer has said what its device reads.
    set: Option<TextureSet>,
    /// Whether everything in `set` is BC7.
    bc7: bool,
    /// What the renderer's arrays may take.
    budget: Option<u64>,
    /// By model, whether `set` has them or not.
    files: HashMap<CookId, Model>,
    named: Vec<Named>,
    by_key: HashMap<(TextureSource, TextureKind), u32>,
    free: Vec<u32>,
    /// Goes up when a handle changes, see [`changed_since`](Self::changed_since).
    pub version: u32,
    /// Handed over in an epoch that the renderer hasn't taken yet.
    sent: Vec<(u64, u16, Arc<CookedTexture>)>,
    scratch: Vec<(u16, Arc<CookedTexture>)>,
    taken: u64,
    seen: Option<u64>,
}

impl TextureTable {
    /// Comes after everything that was acquired from the old library is given back or forgotten.
    pub fn set_library(&mut self, library: Option<&Meshes3D>) {
        if !Meshes3D::is_same(self.library.as_ref(), library) {
            let (version, budget) = (self.version.wrapping_add(1), self.budget);
            *self = Self::default();
            (self.library, self.version, self.budget) = (library.cloned(), version, budget);
        }
    }

    /// Starts with an empty set, for a device that reads BC7 or one that doesn't.
    fn choose(&mut self, bc7: bool) {
        let Some(work) = self.library.as_ref().and_then(|library| library.lock().work()) else { return };
        let version = self.version.wrapping_add(1);
        let mut set = TextureSet::new(work, LAYERS).with_bc7(bc7).with_version(version);
        set.set_budget(self.budget);
        self.files.values().for_each(|model| acquire(&mut set, &model.file));
        for named in &mut self.named {
            // They are looked up again.
            (named.current, named.next, named.failed, named.changed) = (None, None, false, version);
        }
        self.sent.clear();
        (self.set, self.bc7, self.version) = (Some(set), bc7, version);
    }

    /// Before the materials of a frame are looked at. The renderer has all textures up to epoch `taken`, and
    /// `epoch` is the one of this frame. `bc7` is whether its device reads that, once there is one.
    pub fn update(&mut self, taken: u64, epoch: u64, bc7: Option<bool>) {
        if let Some(bc7) = bc7
            && (self.set.is_none() || self.bc7 != bc7)
        {
            self.choose(bc7);
        }
        let Some(library) = &self.library else { return };
        if taken < self.taken {
            // The device is another one, or another scene was drawn in between.
            self.sent.clear();
            if let Some(set) = &mut self.set {
                set.reload();
            }
        }
        self.taken = taken;
        self.sent.retain(|(sent, ..)| *sent > taken);

        if !self.named.is_empty() {
            let mut library = library.lock();
            let version = library.version();
            let changed = self.seen.replace(version) != Some(version);
            for named in self.named.iter_mut().filter(|named| named.users > 0) {
                let is_new = named.current.is_none() && named.next.is_none() && !named.failed;
                if !changed && !is_new {
                    continue;
                }
                let (source, kind) = &named.key;
                if named.ticket.is_none() {
                    named.ticket = library.request_texture(source.clone(), *kind);
                }
                match named.ticket.and_then(|ticket| library.texture_state(ticket)) {
                    Some(CookState::Ready(file)) => {
                        if named.next.or(named.current) == Some(file.id) {
                            continue;
                        }
                        let Some(set) = &mut self.set else { continue };
                        match set.acquire(&file) {
                            Ok(()) => {
                                if let Some(old) = named.next.replace(file.id) {
                                    set.release(old);
                                }
                                named.failed = false;
                            }
                            Err(why) => tell(named, &why.to_string()),
                        }
                    }
                    Some(CookState::Failed(why)) => tell(named, &why.to_string()),
                    Some(_) => {}
                    None => tell(named, "it cannot be loaded"),
                }
            }
        }

        let Some(set) = &mut self.set else { return };
        set.collect(&mut self.scratch);
        self.sent.extend(self.scratch.drain(..).map(|(handle, texture)| (epoch, handle, texture)));
        for named in self.named.iter_mut().filter(|named| named.next.is_some()) {
            if let (Some(why), Some(next)) = (named.next.and_then(|next| set.failure(next)), named.next) {
                let why = why.to_string();
                tell(named, &why);
                set.release(next);
                named.next = None;
            }
            // The old picture stays until the new one is there.
            if let Some(next) = named.next
                && (named.current.is_none() || set.handle(next) != 0)
            {
                named.changed = set.next_version();
                if let Some(old) = std::mem::replace(&mut named.current, named.next.take()) {
                    set.release(old);
                }
            }
        }
        self.version = set.version();
    }

    /// A picture that a component names. `None` for an empty path.
    pub fn named(&mut self, path: &AssetPath, kind: TextureKind) -> Option<TextureUse> {
        if path.is_empty() {
            return None;
        }
        self.source(TextureSource::File(path.clone()), kind)
    }

    /// One that is put together from several first.
    pub fn source(&mut self, source: TextureSource, kind: TextureKind) -> Option<TextureUse> {
        self.library.as_ref()?;
        let key = (source, kind);
        if let Some(at) = self.by_key.get(&key) {
            self.named[*at as usize].users += 1;
            return Some(TextureUse::Named(*at));
        }
        let named = Named { key: key.clone(), ticket: None, current: None, next: None, failed: false, users: 1, changed: self.version };
        let at = match self.free.pop() {
            Some(at) => {
                self.named[at as usize] = named;
                at
            }
            None => {
                self.named.push(named);
                self.named.len() as u32 - 1
            }
        };
        self.by_key.insert(key, at);
        Some(TextureUse::Named(at))
    }

    /// A picture that came with a model.
    pub fn file(&mut self, file: &TextureFile) -> Option<TextureUse> {
        if self.set.is_none() {
            self.library.as_ref()?.lock().work()?;
        }
        let model = self.files.entry(file.id).or_insert_with(|| {
            if let Some(set) = &mut self.set {
                acquire(set, file);
            }
            Model { file: file.clone(), users: 0 }
        });
        model.users += 1;
        Some(TextureUse::File(file.id))
    }

    /// What goes into the material. 0, which is no texture, until the renderer gets it.
    pub fn handle(&self, texture: TextureUse) -> u32 {
        self.picture(texture).zip(self.set.as_ref()).map_or(0, |(id, set)| set.handle(id).into())
    }

    /// Which picture the handle is of, whatever its size. `None` while there is no handle.
    pub fn shown(&self, texture: TextureUse) -> Option<CookId> {
        self.picture(texture).filter(|_| self.handle(texture) != 0)
    }

    fn picture(&self, texture: TextureUse) -> Option<CookId> {
        match texture {
            TextureUse::Named(at) => self.named[at as usize].current,
            TextureUse::File(id) => Some(id),
        }
    }

    /// Whether [`handle`](Self::handle) says something else since [`version`](Self::version) was that.
    pub fn changed_since(&self, texture: TextureUse, version: u32) -> bool {
        let of = |id: CookId| self.set.as_ref().is_some_and(|set| set.changed_since(id, version));
        match texture {
            TextureUse::File(id) => of(id),
            TextureUse::Named(at) => {
                let named = &self.named[at as usize];
                named.changed.wrapping_sub(version) as i32 > 0 || named.current.is_some_and(of)
            }
        }
    }

    /// What the renderer's arrays may take.
    pub fn set_budget(&mut self, bytes: u64) {
        self.budget = Some(bytes);
        if let Some(set) = &mut self.set {
            set.set_budget(self.budget);
        }
    }

    /// Somebody sees it with this many texels each way, if it had them. After all of them comes [`settle`](Self::settle).
    pub fn see(&mut self, texture: TextureUse, texels: f32) {
        let Some(set) = &mut self.set else { return };
        match texture {
            TextureUse::File(id) => set.see(id, texels),
            TextureUse::Named(at) => {
                let named = &self.named[at as usize];
                [named.current, named.next].into_iter().flatten().for_each(|id| set.see(id, texels));
            }
        }
    }

    /// Starts to load what is seen larger or smaller than it is.
    pub fn settle(&mut self) {
        if let Some(set) = &mut self.set {
            set.settle();
        }
    }

    /// Whether a texture is on its way, also one that is there already in another size.
    pub fn is_busy(&self) -> bool {
        self.is_loading() || self.set.as_ref().is_some_and(TextureSet::is_busy)
    }

    /// Acquire what replaces it first, so that a texture in both stays where it is.
    pub fn release(&mut self, texture: TextureUse) {
        match texture {
            TextureUse::File(id) => {
                let Some(model) = self.files.get_mut(&id) else { return };
                model.users -= 1;
                if model.users == 0 {
                    self.files.remove(&id);
                    if let Some(set) = &mut self.set {
                        set.release(id);
                    }
                }
            }
            TextureUse::Named(at) => {
                let named = &mut self.named[at as usize];
                named.users -= 1;
                if named.users > 0 {
                    return;
                }
                if let Some(set) = &mut self.set {
                    [named.current.take(), named.next.take()].into_iter().flatten().for_each(|id| set.release(id));
                }
                if let (Some(ticket), Some(library)) = (named.ticket.take(), &self.library) {
                    library.lock().release(ticket);
                }
                self.by_key.remove(&named.key);
                self.free.push(at);
            }
        }
    }

    pub fn is_loading(&self) -> bool {
        let cooking =
            |named: &Named| named.users > 0 && !named.failed && (named.current.is_none() || named.next.is_some());
        let files = self.set.as_ref().map_or(!self.files.is_empty(), TextureSet::is_loading);
        files || self.named.iter().any(cooking)
    }

    /// Layers that each of the renderer's arrays has to have.
    pub fn layers(&self) -> [u16; TEXTURE_ARRAYS] {
        self.set.as_ref().map(TextureSet::layers).unwrap_or_default()
    }

    /// Everything the renderer has not said it took.
    pub fn send(&self, into: &mut Vec<(u16, Arc<CookedTexture>)>) {
        into.extend(self.sent.iter().map(|(_, handle, texture)| (*handle, texture.clone())));
    }
}

impl Drop for TextureTable {
    fn drop(&mut self) {
        if let Some(library) = &self.library {
            let mut library = library.lock();
            self.named.iter().filter_map(|named| named.ticket).for_each(|ticket| library.release(ticket));
        }
    }
}

fn acquire(set: &mut TextureSet, file: &TextureFile) {
    if let Err(why) = set.acquire(file) {
        log_warning!("{} is drawn without its texture: {why}.", file.name);
    }
}

fn tell(named: &mut Named, why: &str) {
    if !std::mem::replace(&mut named.failed, true) {
        log_warning!("The texture {} is not drawn: {why}.", named.key.0.title());
    }
}

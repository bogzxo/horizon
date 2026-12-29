//! The textures of one scene: which pictures its materials name, and which of them the renderer has.

use std::collections::HashMap;

use crate::assets3d::{AssetPath, CookId, CookState, CookTicket, TextureFile, TextureKind, TextureSet, TextureSource};
use crate::components3d::GroundMasks3D;
use crate::core::diagnostics::SlowRender;
use crate::core::log_warning;
use crate::render3d::trial::KEEP_SCENE;
use crate::render3d::{TEXTURE_ARRAYS, TexturePart};

use super::link::Heritage;
use super::meshes::Meshes3D;
use super::painted::Canvas;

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
    /// It failed since the last update, which is a change for those who waited for it.
    gave_up: bool,
    users: u32,
    /// The table's version since which `current` is what it is.
    changed: u32,
    /// Shown in place of `current`.
    painted: Option<Box<Painted>>,
}

/// A picture that somebody paints, see [`GroundMasks3D`].
struct Painted {
    id: CookId,
    canvas: Canvas,
    /// The version of the mask it shows.
    seen: u64,
    /// Nobody paints any more, and it stays until the file is there. Holds which one was there before.
    leaving: Option<Option<CookId>>,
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
    covered: bool,
    /// By model, whether `set` has them or not.
    files: HashMap<CookId, Model>,
    named: Vec<Named>,
    by_key: HashMap<(TextureSource, TextureKind), u32>,
    free: Vec<u32>,
    /// Goes up when a handle changes, see [`MaterialTable::follow`](super::materials::MaterialTable::follow).
    pub version: u32,
    /// Handed over in an epoch that the renderer hasn't taken yet.
    sent: Vec<(u64, TexturePart)>,
    /// Those of them that are sharper than what was there, by how many levels.
    sharper: Vec<(u64, u16, u8)>,
    scratch: Vec<TexturePart>,
    taken: u64,
    seen: Option<u64>,
    /// [`TextureSet::moves`] when [`names`](Self::names) said last what is behind the handles, and which epochs were on
    /// their way.
    named_at: Option<(u32, u64)>,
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

    /// Starts with an empty set, for a device that reads BC7 or one that doesn't. If another scene was drawn on it before,
    /// `heritage` is what is still there of it.
    fn choose(&mut self, bc7: bool, heritage: Option<Heritage>) {
        let Some(work) = self.library.as_ref().and_then(|library| library.lock().work()) else { return };
        let version = self.version.wrapping_add(1);
        let mut set = TextureSet::new(work, LAYERS).with_bc7(bc7).with_version(version);
        set.set_budget(self.budget);
        set.cover(self.covered);
        if let Some(Heritage { maps, layers }) = heritage {
            set.inherit(&maps, layers);
        }
        self.files.values().for_each(|model| acquire(&mut set, &model.file));
        for named in &mut self.named {
            // They are looked up again.
            (named.current, named.next, named.failed, named.changed) = (None, None, false, version);
            named.painted = None;
        }
        self.sent.clear();
        self.sharper.clear();
        (self.set, self.bc7, self.version, self.named_at) = (Some(set), bc7, version, None);
        // The set is as new as the renderer's last word.
        self.taken = 0;
    }

    /// Whether something covers the picture of this frame.
    pub fn cover(&mut self, on: bool) {
        self.covered = on;
        if let Some(set) = &mut self.set {
            set.cover(on);
        }
    }

    /// Before the materials of a frame are looked at. The renderer has all textures up to epoch `taken`, and
    /// `epoch` is the one of this frame. `bc7` is whether its device reads that, once there is one, and `heritage` what it
    /// said of the scene before when it came to this one.
    pub fn update(&mut self, taken: u64, epoch: u64, bc7: Option<bool>, heritage: Option<Heritage>, masks: Option<&GroundMasks3D>) {
        if bc7.is_none() && self.set.is_some() && KEEP_SCENE.on() {
            // The renderer has gone to another scene. What is behind the handles when it comes back nobody knows.
            self.set = None;
            self.version = self.version.wrapping_add(1);
            self.sent.clear();
            self.sharper.clear();
        }
        if let Some(bc7) = bc7
            && (self.set.is_none() || self.bc7 != bc7 || heritage.is_some())
        {
            self.choose(bc7, heritage);
        }
        if self.library.is_none() {
            return;
        }
        if taken < self.taken {
            // The device is another one, or another scene was drawn in between.
            self.sent.clear();
            if let Some(set) = &mut self.set {
                set.reload();
            }
        }
        self.taken = taken;
        self.sent.retain(|(sent, ..)| *sent > taken);
        self.sharper.retain(|(sent, ..)| *sent > taken);
        self.paint(masks);
        let Some(library) = &self.library else { return };

        if !self.named.is_empty() {
            let slow = SlowRender::scope("the library of assets", "answer");
            let mut library = library.lock();
            drop(slow);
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
                    None => tell(named, "loading failed"),
                }
            }
        }

        let Some(set) = &mut self.set else { return };
        set.collect(&mut self.scratch);
        self.sent.extend(self.scratch.drain(..).map(|part| (epoch, part)));
        self.sharper.extend(set.sharper().iter().map(|(handle, levels)| (epoch, *handle, *levels)));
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
        for named in &mut self.named {
            if std::mem::take(&mut named.gave_up) {
                named.changed = set.next_version();
            }
            // The file takes over once it is there and is another one than before.
            let left = named.painted.as_ref().and_then(|painted| painted.leaving);
            let is_there = |id: &CookId| set.handle(*id) != 0 && named.next.is_none();
            if let Some(before) = left
                && named.current.filter(is_there).is_some_and(|id| Some(id) != before)
                && let Some(painted) = named.painted.take()
            {
                set.release(painted.id);
                named.changed = set.next_version();
            }
        }
        self.version = set.version();
    }

    /// Takes over what was painted since the last frame.
    fn paint(&mut self, masks: Option<&GroundMasks3D>) {
        let (Some(set), Some(library)) = (&mut self.set, &self.library) else { return };
        for (at, named) in self.named.iter_mut().enumerate().filter(|(_, named)| named.users > 0) {
            let (TextureSource::File(path), kind) = &named.key else { continue };
            let seen = named.painted.as_ref().map(|painted| painted.seen);
            let Some((paint, version, changed)) = masks.and_then(|masks| masks.since(path, seen)) else {
                if let Some(painted) = named.painted.as_mut().filter(|painted| painted.leaving.is_none()) {
                    // The file is read as it is now. Asked for anew it would be the one from before, which is kept for a while.
                    library.lock().changed(path);
                    (painted.leaving, named.failed) = (Some(named.next.or(named.current)), false);
                    self.seen = None;
                }
                continue;
            };
            let [width, height] = paint.pixels();
            let size = crate::assets3d::size_for(width, height);
            if let Some(painted) = named.painted.as_mut().filter(|painted| painted.canvas.size() == size) {
                painted.leaving = None;
                if painted.seen == version {
                    continue;
                }
                painted.seen = version;
                painted.canvas.renew(paint, changed);
                set.paint(painted.id, *kind, painted.canvas.picture());
                continue;
            }
            // No cooked file has this name, because those are made from what is in them.
            let mut name = [0; 32];
            name[..8].copy_from_slice(b"painted ");
            name[8..12].copy_from_slice(&(at as u32).to_le_bytes());
            name[12..16].copy_from_slice(&size.to_le_bytes());
            let slow = SlowRender::scope("a painted mask", "pack for the first time");
            let (id, canvas) = (CookId(name), Canvas::new(paint, size, self.bc7));
            drop(slow);
            if !set.paint(id, *kind, canvas.picture()) {
                continue;
            }
            named.changed = set.next_version();
            if let Some(old) = named.painted.replace(Box::new(Painted { id, canvas, seen: version, leaving: None })) {
                set.release(old.id);
            }
        }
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
        let named = Named { key: key.clone(), ticket: None, current: None, next: None, failed: false, gave_up: false, users: 1, changed: self.version, painted: None };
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

    /// The renderer doesn't have it yet, and it is still on its way.
    pub fn is_coming(&self, texture: TextureUse) -> bool {
        let has_failed = match texture {
            TextureUse::Named(at) => self.named[at as usize].failed,
            TextureUse::File(id) => self.set.as_ref().is_some_and(|set| set.failure(id).is_some()),
        };
        self.set.is_some() && !has_failed && self.handle(texture) == 0
    }

    /// Which picture the handle is of, whatever its size. `None` while there is no handle.
    pub fn shown(&self, texture: TextureUse) -> Option<CookId> {
        self.picture(texture).filter(|_| self.handle(texture) != 0)
    }

    fn picture(&self, texture: TextureUse) -> Option<CookId> {
        match texture {
            TextureUse::Named(at) => {
                let named = &self.named[at as usize];
                let there = |id: &CookId| self.set.as_ref().is_some_and(|set| set.handle(*id) != 0);
                named.painted.as_ref().map(|painted| painted.id).filter(there).or(named.current)
            }
            TextureUse::File(id) => Some(id),
        }
    }

    /// The handle of a picture that [`shown`](Self::shown) named, 0 if it is gone.
    pub fn handle_of(&self, picture: CookId) -> u32 {
        self.set.as_ref().map_or(0, |set| set.handle(picture).into())
    }

    /// Whether [`shown`](Self::shown) says something else since [`version`](Self::version) was that.
    pub fn changed_since(&self, texture: TextureUse, version: u32) -> bool {
        let of = |id: CookId| match &self.set {
            Some(set) => set.came_or_went_since(id, version),
            None => self.version.wrapping_sub(version) as i32 > 0,
        };
        match texture {
            TextureUse::File(id) => of(id),
            TextureUse::Named(at) => {
                let named = &self.named[at as usize];
                let painted = named.painted.as_ref().map(|painted| painted.id);
                named.changed.wrapping_sub(version) as i32 > 0 || [named.current, painted].into_iter().flatten().any(of)
            }
        }
    }

    /// Which texture is behind which handle, and the epoch in which it was sent, if that is something else than what was said
    /// last. The renderer tells the next scene.
    pub fn names(&mut self) -> Option<impl Iterator<Item = (u16, CookId, u64)> + '_> {
        let now = (self.set.as_ref().map_or(0, TextureSet::moves), self.sent.last().map_or(0, |(epoch, ..)| *epoch));
        if self.named_at.replace(now) == Some(now) {
            return None;
        }
        let sent = &self.sent;
        let epoch_of = move |handle: u16| sent.iter().rev().find(|(_, sent)| sent.handle == handle).map_or(0, |(epoch, ..)| *epoch);
        let places = self.set.iter().flat_map(TextureSet::places);
        Some(places.map(move |(handle, id)| (handle, id, epoch_of(handle))))
    }

    /// What the renderer's arrays may take.
    pub fn set_budget(&mut self, bytes: u64) {
        self.budget = Some(bytes);
        if let Some(set) = &mut self.set {
            set.set_budget(self.budget);
        }
    }

    /// Somebody sees it with this many texels each way, if it had them, before the camera or only near it. After all of
    /// them comes [`settle`](Self::settle).
    pub fn see(&mut self, texture: TextureUse, texels: f32, is_before: bool) {
        let Some(set) = &mut self.set else { return };
        match texture {
            TextureUse::File(id) => set.see(id, texels, is_before),
            TextureUse::Named(at) => {
                let named = &self.named[at as usize];
                [named.current, named.next].into_iter().flatten().for_each(|id| set.see(id, texels, is_before));
            }
        }
    }

    /// Starts to load what is seen larger or smaller than it is.
    pub fn settle(&mut self) {
        if let Some(set) = &mut self.set {
            set.settle();
        }
    }

    /// How many textures are still to come, in any size. See [`TextureSet::unsettled`].
    pub fn unsettled(&self) -> usize {
        self.loading() + self.set.as_ref().map_or(0, TextureSet::unsettled)
    }

    /// Nobody looks at any of them.
    pub fn look_away(&mut self) {
        if let Some(set) = &mut self.set {
            set.look_away();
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
                    let painted = named.painted.take().map(|painted| painted.id);
                    [named.current.take(), named.next.take(), painted].into_iter().flatten().for_each(|id| set.release(id));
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
        self.loading() > 0
    }

    /// How many textures aren't there at all yet, or still the old ones.
    pub fn loading(&self) -> usize {
        let cooking =
            |named: &&Named| named.users > 0 && !named.failed && (named.current.is_none() || named.next.is_some());
        let files = self.set.as_ref().map_or(self.files.len(), TextureSet::loading);
        files + self.named.iter().filter(cooking).count()
    }

    /// Bytes of the textures in main memory.
    pub fn held(&self) -> u64 {
        let sent = self.sent.iter().map(|(_, part)| part.texture.part(part.rows.start, u64::MAX).1).sum::<u64>();
        self.set.as_ref().map_or(0, TextureSet::on_the_way) + sent
    }

    /// Layers that each of the renderer's arrays has to have.
    pub fn layers(&self) -> [u16; TEXTURE_ARRAYS] {
        self.set.as_ref().map(TextureSet::layers).unwrap_or_default()
    }

    /// Everything the renderer has not said it took.
    pub fn send(&self, into: &mut Vec<TexturePart>) {
        into.extend(self.sent.iter().map(|(_, part)| part.clone()));
    }

    /// Which of them are sharper than what is there, and by how many levels.
    pub fn sharper(&self) -> impl Iterator<Item = (u16, u8)> + '_ {
        self.sharper.iter().map(|(_, handle, levels)| (*handle, *levels))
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
    // What somebody paints has no file before it is saved for the first time.
    let is_painted = named.painted.as_ref().is_some_and(|painted| painted.leaving.is_none());
    if std::mem::replace(&mut named.failed, true) {
        return;
    }
    named.gave_up = true;
    if !is_painted {
        log_warning!("The texture {} is not drawn: {why}.", named.key.0.title());
    }
}

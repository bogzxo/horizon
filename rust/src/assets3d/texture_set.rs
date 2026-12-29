//! Which texture is in which layer of the renderer's twelve arrays, and how large it is there.

use std::collections::{BTreeSet, HashMap, VecDeque};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use web_time::Instant;

use super::service::locked;
use super::texture::SIZES;
use super::{CookFailure, CookId, Mender, TextureFile, TextureKind};
use crate::core::threading::{WorkItem, WorkScheduler};
use crate::render3d::api::{CookedTexture, TEXTURE_ARRAYS, TexturePart};
use crate::render3d::material::textures::grown;
use crate::render3d::trial::MAPS_ALONE;

/// Bits of a handle, from the top: it is one at all, the kind, the size, the layer. 0 is no texture.
const PRESENT: u16 = 1 << 15;
const LAYER_BITS: u32 = 11;
/// Textures in memory on their way to the GPU: this many whatever they take, and more while all of them together
/// stay below [`BYTES_AT_ONCE`]. In blocks one of 2048 pixels takes 6 MB with its mips, and in plain numbers one of
/// 4096 takes 87 MB.
const AT_ONCE: usize = 2;
const MOST_AT_ONCE: usize = 8;
const BYTES_AT_ONCE: u64 = 64 << 20;
/// What goes to the renderer in one frame, where the thread that draws copies it. What is there already and only gets
/// larger can wait for a frame more, and goes in smaller parts that nobody notices.
const BYTES_A_FRAME: u64 = 16 << 20;
const LARGER_A_FRAME: u64 = 4 << 20;
/// As many times as much of all this while something covers the picture, where a frame that takes longer disturbs nobody.
const COVERED: usize = 4;
/// A texture that is seen smaller now keeps its size for this long, so that turning around loads nothing again.
const PATIENCE: Duration = Duration::from_secs(2);
/// A texture gets this many times the texels it is seen with, so that the next size is there before anybody could tell.
const EARLY: f32 = 1.1;
/// Changes of size that are on their way at once. The others wait, and those that are needed most go first.
const CHANGES: usize = 16;
/// How often another size of a texture is read before it stays as it is, and how long after the first failure it is read again. Each
/// further wait is twice as long.
const TRIES: u32 = 4;
const AGAIN: Duration = Duration::from_millis(250);

/// Bytes from which on an array changes its size alone, see [`MAPS_ALONE`]. Until its content is copied the card holds it twice.
const HEAVY: u64 = 16 << 20;
/// After so many calls of [`TextureSet::settle`] without room for a texture nobody waits for it any more, and a warning says so.
const REFUSALS: u32 = 8;
/// Frames for which a texture that the scene before left on the card waits for somebody who uses it.
const LEFT_FOR: u64 = 600;
/// Frames after which the card has given an array back that was copied.
const COPYING: u64 = 4;

type Loaded = Arc<Mutex<Option<Result<CookedTexture, CookFailure>>>>;

/// One layer of one array.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place(u16);

impl Place {
    fn new(array: usize, layer: u16) -> Self {
        Self(PRESENT | (array as u16) << LAYER_BITS | layer)
    }
    fn array(self) -> usize {
        usize::from((self.0 & !PRESENT) >> LAYER_BITS)
    }
    fn layer(self) -> u16 {
        self.0 & ((1 << LAYER_BITS) - 1)
    }
    /// Which of [`SIZES`].
    fn size(self) -> usize {
        self.array() % SIZES.len()
    }
}

struct Entry {
    file: TextureFile,
    /// Which of [`SIZES`] the file has.
    most: usize,
    users: u32,
    /// Where the renderer has it.
    place: Option<Place>,
    /// Where it is going to be.
    coming: Option<Place>,
    failure: Option<CookFailure>,
    /// How often another size of it couldn't be read, and when it is read again.
    tries: u32,
    again: Option<Instant>,
    /// One that is painted has no file, and this is how it looks now.
    painted: Option<Arc<CookedTexture>>,
    /// Texels each way that were asked for since the last [`TextureSet::settle`], and up to that one.
    seen: f32,
    saw: f32,
    /// Whether that was before the camera, in the same two steps.
    seen_before: bool,
    saw_before: bool,
    /// When it last needed the size it has.
    needed: Instant,
    /// The [`TextureSet::version`] since which it has a handle, or none. Another size is another handle and changes nothing here.
    version: u32,
}

impl Entry {
    /// Whether it is on its way and nothing is there to be drawn until it has come.
    fn is_awaited(&self) -> bool {
        self.place.is_none() && self.coming.is_some()
    }
}

struct Loading {
    id: CookId,
    size: usize,
    /// Whose end says that no answer will come any more. In a browser one always comes.
    item: Option<Arc<WorkItem>>,
    result: Loaded,
    bytes: u64,
    /// What came, while it goes to the renderer: where to, and how many rows of it are there.
    texture: Option<Arc<CookedTexture>>,
    to: Option<Place>,
    rows: u32,
}

/// What a texture takes with all of its mips.
fn bytes(size: u32, blocks: bool) -> u64 {
    u64::from(size).pow(2) * if blocks { 4 } else { 16 } / 3
}

/// The array for a size, which is one of [`SIZES`].
fn array_of(kind: TextureKind, size: usize) -> usize {
    let kind = match kind {
        TextureKind::Color | TextureKind::Holes => 0,
        TextureKind::Data => 1,
        TextureKind::Normal => 2,
    };
    kind * SIZES.len() + size
}

/// Layers of one array.
#[derive(Default)]
struct Layers {
    /// How many the renderer has, or will have with the next world.
    room: u32,
    /// Layers from here on are free.
    end: u16,
    /// Those below `end` that are free too. The lowest is taken first, so that the array can get shorter.
    free: BTreeSet<u16>,
}

impl Layers {
    fn take(&mut self, most: u32) -> Option<u16> {
        self.free.pop_first().or_else(|| {
            (u32::from(self.end) < most).then(|| {
                self.end += 1;
                self.end - 1
            })
        })
    }

    fn give_back(&mut self, layer: u16) {
        self.free.insert(layer);
        while self.end > 0 && self.free.remove(&(self.end - 1)) {
            self.end -= 1;
        }
    }

    /// How many layers there have to be. An array gets shorter when it is still so with a quarter more in it, because
    /// each time all of it is copied. While the budget is `tight` it keeps nothing to spare.
    fn wanted(&self, size: usize, most: u32, tight: bool) -> u32 {
        let end = u32::from(self.end);
        let spare = |used: u32| if tight { 0 } else { used / 4 + 1 };
        let less = |used: u32| if used == 0 { 0 } else { grown(size, 0, used + spare(used), most) };
        if end > self.room { grown(size, self.room, end, most) } else { self.room.min(less(end)) }
    }

    /// Whether the array could be shorter if this layer were one of the free ones further down.
    fn is_loose(&self, layer: u16, size: usize, most: u32, tight: bool) -> bool {
        let used = self.end - self.free.len() as u16;
        layer >= used && Self { room: self.room, end: used, free: BTreeSet::new() }.wanted(size, most, tight) < self.room
    }
}

/// Gives textures their handles, and loads them in the background.
///
/// [`acquire`](Self::acquire) a texture for each material that uses it and [`release`](Self::release) it for each
/// that no longer does. Call [`collect`](Self::collect) once for every world that goes to the renderer, and write
/// [`handle`](Self::handle) into the materials of that same world.
///
/// Every texture is there in full, unless there is a [`budget`](Self::set_budget). Then each starts small and gets as
/// large as somebody [`sees`](Self::see) it.
pub struct TextureSet {
    /// Browsers load without it.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    work: Arc<WorkScheduler>,
    most_layers: u32,
    entries: HashMap<CookId, Entry>,
    /// Four sizes of colours, then the same four of plain numbers and of normals.
    arrays: [Layers; TEXTURE_ARRAYS],
    waiting: VecDeque<CookId>,
    /// What the scene before left on the card and nobody uses yet, see [`inherit`](Self::inherit), and until which frame.
    left: HashMap<CookId, Place>,
    left_until: u64,
    /// Goes up when [`places`](Self::places) says something else.
    moves: u32,
    /// Those from [`paint`](Self::paint) that have to go to the renderer.
    repainted: Vec<CookId>,
    loading: Vec<Loading>,
    /// Freed layers, and the frame in which they were.
    freed: VecDeque<(u64, Place)>,
    /// See [`sharper`](Self::sharper).
    sharper: Vec<(u16, u8)>,
    /// The frame in which a [`HEAVY`] array last changed its size.
    copied: Option<u64>,
    frame: u64,
    version: u32,
    bc7: bool,
    budget: Option<u64>,
    /// In the last [`settle`](Self::settle) something had to stay smaller than it is seen, because others had the room.
    short: bool,
    /// The arrays would take more than the budget with the layers that they keep to spare, so they keep none.
    tight: bool,
    /// How often in a row [`settle`](Self::settle) found no room for some texture and nothing that could make any.
    refusals: u32,
    /// How many textures are to get sharper that nothing is loaded for yet, as of the last [`settle`](Self::settle), and whether one
    /// came since.
    owed: usize,
    has_news: bool,
    /// 1, or [`COVERED`].
    haste: usize,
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
            left: HashMap::new(),
            left_until: 0,
            moves: 0,
            repainted: vec![],
            loading: vec![],
            freed: VecDeque::new(),
            sharper: vec![],
            copied: None,
            frame: 0,
            version: 0,
            bc7: false,
            budget: None,
            short: false,
            tight: false,
            refusals: 0,
            owed: 0,
            has_news: false,
            haste: 1,
        }
    }

    /// Lets the [`version`](Self::version) count on from that of another set.
    pub fn with_version(mut self, version: u32) -> Self {
        self.version = version;
        self
    }

    /// Loads all textures in BC7 and normal maps in BC5, a quarter of the memory. For a device that can read it, and
    /// before the first texture: one array has one format.
    pub fn with_bc7(mut self, on: bool) -> Self {
        assert!(self.entries.is_empty(), "the format is chosen before the first texture");
        self.bc7 = on;
        self
    }

    /// How many bytes the arrays may take on the card. With a budget somebody has to say with [`see`](Self::see) how
    /// large the textures are seen, and [`settle`](Self::settle) after that.
    pub fn set_budget(&mut self, bytes: Option<u64>) {
        self.budget = bytes;
    }

    /// Whether something covers the picture. More is loaded at once then.
    pub fn cover(&mut self, on: bool) {
        self.haste = if on { COVERED } else { 1 };
    }

    /// Adds a user of the texture. The first one reserves a layer and starts to load it. When a material changes,
    /// acquire its new textures before the old ones are released, so that those in both stay where they are.
    pub fn acquire(&mut self, texture: &TextureFile) -> Result<(), CookFailure> {
        if let Some(entry) = self.entries.get_mut(&texture.id) {
            entry.users += 1;
            return Ok(());
        }
        if let Some(entry) = self.inherited(texture) {
            self.entries.insert(texture.id, entry);
            self.moves = self.moves.wrapping_add(1);
            return Ok(());
        }
        let no_room = |layers| CookFailure::NoRoom { texture: texture.name.to_string(), size: texture.size, layers };
        let most = SIZES.iter().position(|size| *size == texture.size).ok_or_else(|| no_room(0))?;
        // Where sizes change anyway, another one is better than nothing.
        let mut sizes = if self.budget.is_some() { 0..=most } else { most..=most };
        let place = sizes.find_map(|size| self.reserve(texture.kind, size));
        let place = place.ok_or_else(|| no_room(self.most_layers))?;
        let entry = Entry {
            file: texture.clone(),
            most,
            users: 1,
            place: None,
            coming: Some(place),
            failure: None,
            tries: 0,
            again: None,
            painted: None,
            seen: 0.0,
            saw: 0.0,
            seen_before: false,
            saw_before: false,
            needed: Instant::now(),
            version: self.version,
        };
        self.entries.insert(texture.id, entry);
        self.waiting.push_back(texture.id);
        self.load_next();
        Ok(())
    }

    /// The renderer still has the textures of the scene before: which one lies behind which handle, and how many layers each
    /// of its arrays has. Whoever acquires one of them finds it there and loads nothing. Those that nobody wants leave after a
    /// while, or as soon as there is no room. Call it before the first texture.
    pub fn inherit(&mut self, maps: &[(u16, CookId)], layers: [u32; TEXTURE_ARRAYS]) {
        assert!(self.entries.is_empty(), "layers are taken over before the first texture");
        for (array, layers) in self.arrays.iter_mut().zip(layers) {
            array.room = layers.min(self.most_layers);
        }
        for (handle, id) in maps {
            let place = Place(*handle);
            let Some(array) = self.arrays.get_mut(place.array()) else { continue };
            if u32::from(place.layer()) >= array.room {
                continue;
            }
            while array.end <= place.layer() {
                array.free.insert(array.end);
                array.end += 1;
            }
            // While it changed its size it was there twice.
            if array.free.remove(&place.layer())
                && let Some(other) = self.left.insert(*id, place)
            {
                let place = if other.size() > place.size() { self.left.insert(*id, other).unwrap_or(place) } else { other };
                self.arrays[place.array()].give_back(place.layer());
            }
        }
        self.left_until = self.frame + LEFT_FOR;
        self.moves = self.moves.wrapping_add(1);
    }

    /// The entry of a texture that the scene before left on the card. Without a budget it has to have its full size.
    fn inherited(&mut self, texture: &TextureFile) -> Option<Entry> {
        let place = self.left.remove(&texture.id)?;
        let most = SIZES.iter().position(|size| *size == texture.size).unwrap_or(0);
        let fits = if self.budget.is_some() { place.size() <= most } else { place.size() == most };
        if !fits || array_of(texture.kind, place.size()) != place.array() {
            self.arrays[place.array()].give_back(place.layer());
            return None;
        }
        Some(Entry {
            file: texture.clone(),
            most,
            users: 1,
            place: Some(place),
            coming: None,
            failure: None,
            tries: 0,
            again: None,
            painted: None,
            seen: 0.0,
            saw: 0.0,
            seen_before: false,
            saw_before: false,
            needed: Instant::now(),
            version: self.version,
        })
    }

    /// Nobody draws with what is still left of the scene before, so its layers are free at once.
    fn let_go(&mut self) {
        for (_, place) in self.left.drain() {
            self.arrays[place.array()].give_back(place.layer());
        }
        self.moves = self.moves.wrapping_add(1);
    }

    /// Which texture is behind which handle, for [`inherit`](Self::inherit). Without those that are painted, which only their
    /// own scene knows. [`moves`](Self::moves) is another number when it may have changed.
    pub fn places(&self) -> impl Iterator<Item = (u16, CookId)> + '_ {
        let files = self.entries.iter().filter(|(_, entry)| entry.painted.is_none());
        let own = files.filter_map(|(id, entry)| Some((entry.place?.0, *id)));
        own.chain(self.left.iter().map(|(id, place)| (place.0, *id)))
    }

    pub fn moves(&self) -> u32 {
        self.moves
    }

    /// Shows a picture that lies in memory, in the format of this set. The first time it takes a layer and counts as
    /// one user. After that it goes to the same layer again, so that the materials stay as they are. `false` without room.
    pub fn paint(&mut self, id: CookId, kind: TextureKind, picture: CookedTexture) -> bool {
        if !self.entries.contains_key(&id) {
            let size = SIZES.iter().position(|size| *size == picture.size);
            let Some((size, place)) = size.and_then(|size| Some((size, self.reserve(kind, size)?))) else {
                return false;
            };
            let name = "painted texture".into();
            let file = TextureFile { id, name, file: Default::default(), size: picture.size, kind, mender: Mender::default() };
            let entry = Entry {
                file,
                most: size,
                users: 1,
                place: None,
                coming: Some(place),
                failure: None,
                tries: 0,
                again: None,
                painted: None,
                seen: 0.0,
                saw: 0.0,
                seen_before: false,
                saw_before: false,
                needed: Instant::now(),
                version: self.version,
            };
            self.entries.insert(id, entry);
        }
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.painted = Some(Arc::new(picture));
        }
        if !self.repainted.contains(&id) {
            self.repainted.push(id);
        }
        true
    }

    /// Takes one user away. The layer of a texture without users is free after one whole frame, because the
    /// renderer may still draw the last one.
    pub fn release(&mut self, id: CookId) {
        let Some(entry) = self.entries.get_mut(&id) else { return };
        entry.users -= 1;
        if entry.users == 0 {
            let places = [entry.place, entry.coming];
            self.freed.extend(places.into_iter().flatten().map(|place| (self.frame, place)));
            self.entries.remove(&id);
            self.moves = self.moves.wrapping_add(1);
            self.waiting.retain(|waiting| *waiting != id);
        }
    }

    /// What a material holds. 0, which is no texture, until the texture went to the renderer.
    pub fn handle(&self, id: CookId) -> u16 {
        self.entries.get(&id).and_then(|entry| entry.place).map_or(0, |place| place.0)
    }

    /// Whether the texture has come or gone since `version` was the [`version`](Self::version). When it only comes in another
    /// size this is `false`, and [`handle`](Self::handle) says something else all the same.
    pub fn came_or_went_since(&self, id: CookId, version: u32) -> bool {
        self.entries.get(&id).is_some_and(|entry| entry.version.wrapping_sub(version) as i32 > 0)
    }

    /// Goes up when a handle changes.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// A new [`version`](Self::version), for something else that changes with the handles.
    pub fn next_version(&mut self) -> u32 {
        self.version = self.version.wrapping_add(1);
        self.version
    }

    /// Why a texture stays 0.
    pub fn failure(&self, id: CookId) -> Option<&CookFailure> {
        self.entries.get(&id)?.failure.as_ref()
    }

    /// Layers that each array has to have, for
    /// [`RenderWorld3D::texture_layers`](crate::render3d::api::RenderWorld3D::texture_layers).
    pub fn layers(&self) -> [u16; TEXTURE_ARRAYS] {
        self.arrays.each_ref().map(|array| array.room as u16)
    }

    /// Whether some textures aren't there at all yet.
    pub fn is_loading(&self) -> bool {
        self.entries.values().any(Entry::is_awaited)
    }

    /// How many textures aren't there at all yet.
    pub fn loading(&self) -> usize {
        self.entries.values().filter(|entry| entry.is_awaited()).count()
    }

    /// Whether some textures are still on their way, also those that only change their size.
    pub fn is_busy(&self) -> bool {
        !self.waiting.is_empty() || !self.loading.is_empty()
    }

    /// How many textures are or will be loaded in another size, so that whoever looks at them has to go on. It is 0 only after a
    /// [`settle`](Self::settle) that found nothing left to do. One that lacks room or that can't be read doesn't count.
    pub fn unsettled(&self) -> usize {
        let coming = self.entries.values().filter(|entry| entry.place.is_some() && entry.coming.is_some()).count();
        coming + self.owed.max(usize::from(self.has_news && self.budget.is_some()))
    }

    /// Nobody looks at any of them.
    pub fn look_away(&mut self) {
        (self.owed, self.has_news) = (0, false);
    }

    /// Begins a frame: hands over what was loaded since the last one, for
    /// [`RenderWorld3D::textures`](crate::render3d::api::RenderWorld3D::textures). Returns whether any handle
    /// changed, so that materials have to be written again.
    pub fn collect(&mut self, into: &mut Vec<TexturePart>) -> bool {
        self.frame += 1;
        self.sharper.clear();
        if !self.left.is_empty() && self.frame > self.left_until {
            self.let_go();
        }
        while let Some((_, place)) = self.freed.pop_front_if(|(frame, _)| *frame + 2 <= self.frame) {
            self.arrays[place.array()].give_back(place.layer());
        }
        let version = self.version.wrapping_add(1);
        let (mut changed, mut sent) = (false, 0);
        // Large arrays wait for each other, and textures that have no layer yet wait with them.
        let alone = MAPS_ALONE.on();
        let rests = self.copied.is_none_or(|copied| copied + COPYING <= self.frame);
        let rooms = self.arrays.each_ref().map(|array| array.room);
        let is_heavy = |array: usize| alone && u64::from(rooms[array]) * bytes(SIZES[array % SIZES.len()], self.bc7) > HEAVY;
        let is_heavy: [bool; TEXTURE_ARRAYS] = std::array::from_fn(is_heavy);
        let lacks_room = |place: Place| u32::from(place.layer()) >= rooms[place.array()];
        let mut copying: Option<usize> = None;
        let mut repainted = [false; TEXTURE_ARRAYS];
        let haste = self.haste as u64;
        let has_news = &mut self.has_news;
        let (entries, freed, sharper, frame) = (&mut self.entries, &mut self.freed, &mut self.sharper, self.frame);
        self.loading.retain_mut(|Loading { id, size, item, result, texture, to, rows, .. }| {
            let waits = haste == 1 && entries.get(id).is_some_and(|entry| !entry.is_awaited());
            let most = if waits { LARGER_A_FRAME } else { BYTES_A_FRAME * haste };
            if sent >= most {
                return true;
            }
            let coming = entries.get(id).and_then(|entry| entry.coming).filter(|place| place.size() == *size);
            let grows = coming.filter(|place| is_heavy[place.array()] && lacks_room(*place)).map(Place::array);
            if grows.is_some_and(|array| !rests || copying.is_some_and(|other| other != array)) {
                return true;
            }
            let result = match texture.take() {
                Some(texture) => Ok(texture),
                None => {
                    // In this order: a job that has ended has left its result, unless it panicked.
                    let ended = item.as_ref().is_some_and(|item| !item.is_active());
                    match locked(result).take() {
                        Some(result) => result.map(Arc::new),
                        None if ended => Err(CookFailure::Stopped),
                        None => return true,
                    }
                }
            };
            // It may have been released, or released and loaded twice.
            let Some(entry) = entries.get_mut(id) else { return false };
            let Some(place) = entry.coming.filter(|place| place.size() == *size) else { return false };
            match result {
                Ok(came) => {
                    if to.replace(place) != Some(place) {
                        *rows = 0;
                    }
                    let (end, bytes) = came.part(*rows, most - sent);
                    sent += bytes;
                    copying = copying.or(grows);
                    let part = TexturePart { handle: place.0, texture: came.clone(), rows: *rows..end };
                    *rows = end;
                    let is_last = part.is_last();
                    into.push(part);
                    if !is_last {
                        *texture = Some(came);
                        return true;
                    }
                    entry.coming = None;
                    let old = entry.place.replace(place);
                    if old.is_none() {
                        entry.version = version;
                    }
                    let levels = old.map_or(0, |old| place.size().saturating_sub(old.size()));
                    if levels > 0 {
                        sharper.push((place.0, levels as u8));
                    }
                    freed.extend(old.map(|old| (frame, old)));
                    (entry.failure, entry.tries, entry.again, changed) = (None, 0, None, true);
                    *has_news = true;
                }
                Err(failure) => {
                    entry.coming = None;
                    freed.push_back((frame, place));
                    *has_news = true;
                    entry.tries += 1;
                    match entry.place {
                        // It is drawn as it is, so nobody would ever hear of a file that was locked for a moment.
                        Some(_) if entry.tries < TRIES => entry.again = Some(Instant::now() + AGAIN * (1 << (entry.tries - 1))),
                        there => {
                            if let Some(there) = there {
                                let (name, size) = (&entry.file.name, SIZES[there.size()]);
                                crate::core::log_warning!("{name} stays at {size} pixels after {TRIES} attempts to load another size: {failure}");
                            }
                            entry.failure = Some(failure);
                        }
                    }
                }
            }
            false
        });
        for id in self.repainted.drain(..) {
            let Some(entry) = entries.get_mut(&id) else { continue };
            if let Some(place) = entry.coming.take() {
                (entry.place, entry.version, changed) = (Some(place), version, true);
            }
            if let (Some(place), Some(picture)) = (entry.place, &entry.painted) {
                into.push(TexturePart::whole(place.0, picture.clone()));
                repainted[place.array()] |= lacks_room(place);
            }
        }
        if changed {
            self.version = version;
            self.moves = self.moves.wrapping_add(1);
        }
        self.load_next();
        for (number, array) in self.arrays.iter_mut().enumerate() {
            let wanted = array.wanted(number % SIZES.len(), self.most_layers, self.tight);
            // Nothing is copied into an array that goes. What is painted is on its way already.
            if is_heavy[number] && wanted > 0 && wanted != array.room && !repainted[number] {
                let may_shrink = || wanted < array.room && rests && copying.is_none();
                if copying != Some(number) && !may_shrink() {
                    continue;
                }
                copying = Some(number);
            }
            array.room = wanted;
        }
        if copying.is_some() {
            self.copied = Some(self.frame);
        }
        changed
    }

    /// Handles that the last [`collect`](Self::collect) handed over in place of a smaller size, and by how many levels.
    pub fn sharper(&self) -> &[(u16, u8)] {
        &self.sharper
    }

    /// Bytes in main memory that are on their way to the renderer, and those of painted pictures.
    pub fn on_the_way(&self) -> u64 {
        let painted = self.entries.values().filter_map(|entry| entry.painted.as_ref());
        let painted = painted.flat_map(|picture| &picture.mips).map(|mip| mip.len() as u64).sum::<u64>();
        self.loading.iter().map(|loading| loading.bytes).sum::<u64>() + painted
    }

    /// Loads everything again, for a renderer that lost its textures together with its device. Handles are 0 in
    /// the meantime and the same as before after that.
    pub fn reload(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.let_go();
        self.loading.iter_mut().for_each(|loading| loading.rows = 0);
        let ids: Vec<_> = self.entries.keys().copied().collect();
        for id in ids {
            let Some(entry) = self.entries.get_mut(&id) else { continue };
            (entry.failure, entry.version) = (None, self.version);
            (entry.tries, entry.again) = (0, None);
            if entry.painted.is_some() {
                entry.coming = entry.coming.or(entry.place.take());
                if !self.repainted.contains(&id) {
                    self.repainted.push(id);
                }
                continue;
            }
            match (entry.place.take(), entry.coming) {
                // What is on its way arrives all the same.
                (old, Some(_)) => self.freed.extend(old.map(|place| (self.frame, place))),
                (Some(place), None) => {
                    entry.coming = Some(place);
                    self.waiting.push_back(id);
                }
                (None, None) => {
                    let (kind, most) = (entry.file.kind, entry.most);
                    let size = if self.budget.is_some() { 0 } else { most };
                    let place = self.reserve(kind, size);
                    if let (Some(entry), Some(_)) = (self.entries.get_mut(&id), place) {
                        entry.coming = place;
                        self.waiting.push_back(id);
                    }
                }
            }
        }
        self.load_next();
    }

    /// Somebody sees the texture, and there it has room for this many texels each way. Say it for every place, and
    /// the largest counts. What is before the camera somewhere is loaded first. Then call [`settle`](Self::settle).
    pub fn see(&mut self, id: CookId, texels: f32, is_before: bool) {
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.seen = entry.seen.max(texels);
            entry.seen_before |= is_before;
        }
    }

    /// After everything that is seen was named: changes sizes to what they have to be, as far as the budget goes.
    pub fn settle(&mut self) {
        let Some(budget) = self.budget else { return };
        if !self.left.is_empty() && self.taken() > budget {
            self.let_go();
        }
        let now = Instant::now();
        let fits = |seen: f32, most: usize| {
            let size = SIZES[..most].iter().position(|size| *size as f32 >= seen * EARLY);
            size.unwrap_or(most)
        };
        // With too little room all textures lose the same share of their sharpness.
        let mut coarser = 1.0f32;
        while coarser < 64.0 {
            let mut layers = [0; TEXTURE_ARRAYS];
            for entry in self.entries.values() {
                layers[array_of(entry.file.kind, fits(entry.seen / coarser, entry.most))] += 1;
            }
            if self.cost(|array| {
                if layers[array] == 0 { 0 } else { grown(array % SIZES.len(), 0, layers[array], self.most_layers) }
            }) <= budget
            {
                break;
            }
            coarser *= std::f32::consts::SQRT_2;
        }

        // Layers to spare must never keep a texture blurry for which there is room.
        self.tight = self.cost(|array| self.arrays[array].wanted(array % SIZES.len(), self.most_layers, false)) > budget;
        // What is larger than it has to be keeps its size only as long as nobody else needs the room.
        let full = std::mem::take(&mut self.short) || self.taken() > budget;
        let mut changes = vec![];
        let (mut on_the_way, mut owed) = (0, 0);
        for (id, entry) in &mut self.entries {
            entry.saw = std::mem::take(&mut entry.seen);
            entry.saw_before = std::mem::take(&mut entry.seen_before);
            let wanted = fits(entry.saw / coarser, entry.most);
            on_the_way += usize::from(entry.coming.is_some());
            let Some(place) = entry.place.filter(|_| entry.painted.is_none()) else { continue };
            if wanted >= place.size() {
                entry.needed = now;
            }
            if entry.coming.is_some() || entry.failure.is_some() {
                continue;
            }
            if entry.again.is_some_and(|again| now < again) {
                owed += usize::from(wanted > place.size());
                continue;
            }
            if wanted > place.size() {
                let first = if entry.saw_before { 2 } else { 1 };
                changes.push((first, SIZES[wanted] / SIZES[place.size()], entry.saw, *id, wanted));
            } else if wanted < place.size() && (full || now.duration_since(entry.needed) > PATIENCE) {
                // Down first, because that makes room.
                changes.push((3, 0, entry.saw, *id, wanted));
            } else if self.arrays[place.array()].is_loose(place.layer(), place.size(), self.most_layers, self.tight) {
                changes.push((0, 0, entry.saw, *id, place.size()));
            }
        }
        // Then what is before the camera, and of that what is the most levels away from what it has to be.
        changes.sort_unstable_by(|a, b| {
            (b.0, b.1).cmp(&(a.0, a.1)).then(b.2.total_cmp(&a.2)).then(a.3.cmp(&b.3))
        });
        let room = (CHANGES * self.haste).saturating_sub(on_the_way);
        owed += changes.iter().skip(room).filter(|(first, ..)| matches!(first, 1 | 2)).count();
        let (mut refused, mut makes_room) = (0, !self.freed.is_empty());
        for (.., id, size) in changes.into_iter().take(room) {
            let Some((kind, from)) = self.entries.get(&id).and_then(|entry| Some((entry.file.kind, entry.place?))) else {
                continue;
            };
            let old = from.size();
            // Where there is no room for the size it needs it gets one in between.
            let sizes = if size > old { old + 1..=size } else { size..=size };
            let place = sizes.rev().find_map(|size| {
                let place = self.reserve(kind, size)?;
                // It leaves its layer as soon as it is there.
                if size > old && self.taken_without(from) > budget {
                    if !std::mem::replace(&mut self.tight, true) && self.taken_without(from) <= budget {
                        return Some(place);
                    }
                    self.short = true;
                    self.arrays[place.array()].give_back(place.layer());
                    return None;
                }
                Some(place)
            });
            makes_room |= size <= old && place.is_some();
            refused += usize::from(size > old && place.is_none());
            if let (Some(entry), Some(_)) = (self.entries.get_mut(&id), place) {
                entry.coming = place;
                self.waiting.push_back(id);
            }
        }
        // The next calls make others smaller for those that found no room, and some frames later there is some.
        let is_stuck = refused > 0 && !makes_room && on_the_way == 0;
        self.refusals = if is_stuck { self.refusals + 1 } else { 0 };
        if self.refusals == REFUSALS {
            let budget = budget >> 20;
            crate::core::log_warning!("{refused} textures stay less sharp than they are seen: the {budget} MB for textures are used up.");
        }
        self.owed = owed + if self.refusals < REFUSALS { refused } else { 0 };
        self.has_news = false;
        // What isn't there at all comes first, of that what is before the camera, and of that what is seen largest.
        let rank = |id: &CookId| {
            let first = |entry: &Entry| ((entry.is_awaited(), entry.saw_before), entry.saw);
            self.entries.get(id).map_or(((false, false), 0.0), first)
        };
        self.waiting.make_contiguous().sort_by(|a, b| {
            let (a, b) = (rank(a), rank(b));
            b.0.cmp(&a.0).then(b.1.total_cmp(&a.1))
        });
        self.load_next();
    }

    /// What the arrays take on the card.
    pub fn taken(&self) -> u64 {
        self.cost(|array| self.arrays[array].wanted(array % SIZES.len(), self.most_layers, self.tight))
    }

    /// The same once the texture at `left` has gone from there.
    fn taken_without(&self, left: Place) -> u64 {
        let Layers { room, end, free } = &self.arrays[left.array()];
        let mut array = Layers { room: *room, end: *end, free: free.clone() };
        array.give_back(left.layer());
        self.cost(|number| {
            let array = if number == left.array() { &array } else { &self.arrays[number] };
            array.wanted(number % SIZES.len(), self.most_layers, self.tight)
        })
    }

    fn cost(&self, layers: impl Fn(usize) -> u32) -> u64 {
        (0..TEXTURE_ARRAYS).map(|array| u64::from(layers(array)) * bytes(SIZES[array % SIZES.len()], self.bc7)).sum()
    }

    fn reserve(&mut self, kind: TextureKind, size: usize) -> Option<Place> {
        let array = array_of(kind, size);
        let mut layer = self.arrays[array].take(self.most_layers);
        if layer.is_none() && !self.left.is_empty() {
            self.let_go();
            layer = self.arrays[array].take(self.most_layers);
        }
        layer.map(|layer| Place::new(array, layer))
    }

    fn load_next(&mut self) {
        while let Some(id) = self.waiting.front().copied() {
            let Some((entry, place)) = self.entries.get(&id).and_then(|entry| Some((entry, entry.coming?))) else {
                self.waiting.pop_front();
                continue;
            };
            let size = place.size();
            let bytes = bytes(SIZES[size], self.bc7);
            let coming: u64 = self.loading.iter().map(|loading| loading.bytes).sum();
            let most = (MOST_AT_ONCE * self.haste, BYTES_AT_ONCE * self.haste as u64);
            let room = self.loading.len() < most.0 && coming + bytes <= most.1;
            if self.loading.len() >= AT_ONCE && !room {
                return;
            }
            self.waiting.pop_front();
            let (file, result) = (entry.file.clone(), Loaded::default());
            let into = result.clone();
            let bc7 = self.bc7;
            #[cfg(target_arch = "wasm32")]
            let item = {
                wasm_bindgen_futures::spawn_local(async move {
                    let came = file.fetch(bc7, SIZES[size]).await;
                    *locked(&into) = Some(came);
                });
                None
            };
            #[cfg(not(target_arch = "wasm32"))]
            let item = {
                static LOADS: AtomicU64 = AtomicU64::new(0);
                let title = format!("Loading {}", file.name);
                let load = move |_| {
                    let size = SIZES[size];
                    *locked(&into) = Some(if bc7 { file.load_bc7_from(size) } else { file.load_from(size) });
                    Ok(())
                };
                let key = format!("texture-{}", LOADS.fetch_add(1, Ordering::Relaxed));
                Some(self.work.start(key, title, load, None, false))
            };
            self.loading.push(Loading { id, size, item, result, bytes, texture: None, to: None, rows: 0 });
        }
    }
}

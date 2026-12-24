//! Which textures are used together. Thousands of instances look the same, and what is asked of all their textures is asked
//! here once for each kind of them.

use std::collections::HashMap;

use super::textures::{TextureTable, TextureUse, Used};

/// Names a set of textures in the [`UseTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct UsesId(u32);

/// A [`Used`] that can be a key.
type Key = (TextureUse, u32);

struct Set {
    uses: Box<[Used]>,
    users: u32,
    /// Whether a texture of it is another one than in the last frame, whatever its size.
    is_new: bool,
    /// Texels that something with it needs for each metre of a repeat, see [`UseTable::see`].
    texels: f32,
    /// Whether one of those is before the camera.
    is_before: bool,
}

#[derive(Default)]
pub(super) struct UseTable {
    sets: Vec<Set>,
    by_uses: HashMap<Box<[Key]>, u32>,
    free: Vec<u32>,
    key: Vec<Key>,
}

impl UseTable {
    /// Takes the uses, which are given back with [`release`](Self::release). `None` if there are none.
    pub fn acquire(&mut self, uses: &mut Vec<Used>, textures: &mut TextureTable) -> Option<UsesId> {
        if uses.is_empty() {
            return None;
        }
        self.key.clear();
        self.key.extend(uses.iter().map(|used| (used.texture, used.metres.to_bits())));
        if let Some(at) = self.by_uses.get(&self.key[..]) {
            self.sets[*at as usize].users += 1;
            // The set holds them already.
            uses.drain(..).for_each(|used| textures.release(used.texture));
            return Some(UsesId(*at));
        }
        let set = Set { uses: uses.as_slice().into(), users: 1, is_new: false, texels: 0.0, is_before: false };
        uses.clear();
        let at = match self.free.pop() {
            Some(at) => {
                self.sets[at as usize] = set;
                at
            }
            None => {
                self.sets.push(set);
                self.sets.len() as u32 - 1
            }
        };
        self.by_uses.insert(self.key.as_slice().into(), at);
        Some(UsesId(at))
    }

    /// Acquire what replaces it first, so that a texture in both stays where it is.
    pub fn release(&mut self, UsesId(at): UsesId, textures: &mut TextureTable) {
        let set = &mut self.sets[at as usize];
        set.users -= 1;
        if set.users > 0 {
            return;
        }
        let uses = std::mem::take(&mut set.uses);
        self.key.clear();
        self.key.extend(uses.iter().map(|used| (used.texture, used.metres.to_bits())));
        self.by_uses.remove(&self.key[..]);
        self.free.push(at);
        uses.iter().for_each(|used| textures.release(used.texture));
    }

    /// See [`TextureTable::changed_since`].
    pub fn changed_since(&self, UsesId(at): UsesId, textures: &TextureTable, version: u32) -> bool {
        self.sets[at as usize].uses.iter().any(|used| textures.changed_since(used.texture, version))
    }

    /// Finds out for [`is_new`](Self::is_new) which sets have changed since the table had that version, and whether any has.
    pub fn compare(&mut self, textures: &TextureTable, version: u32) -> bool {
        let mut any = false;
        for set in &mut self.sets {
            set.is_new = set.uses.iter().any(|used| textures.changed_since(used.texture, version));
            any |= set.is_new;
        }
        any
    }

    pub fn is_new(&self, UsesId(at): UsesId) -> bool {
        self.sets[at as usize].is_new
    }

    /// Somebody has something with it near that needs so many texels a metre, and maybe before the camera. After
    /// everybody comes [`tell`](Self::tell).
    pub fn see(&mut self, UsesId(at): UsesId, texels: f32, is_before: bool) {
        let set = &mut self.sets[at as usize];
        set.texels = set.texels.max(texels);
        set.is_before |= is_before;
    }

    /// Forgets what was seen.
    pub fn look_away(&mut self) {
        self.sets.iter_mut().for_each(|set| (set.texels, set.is_before) = (0.0, false));
    }

    /// Hands on what was seen of each set, and starts again.
    pub fn tell(&mut self, textures: &mut TextureTable) {
        for set in &mut self.sets {
            let (texels, is_before) = (std::mem::take(&mut set.texels), std::mem::take(&mut set.is_before));
            if texels > 0.0 {
                set.uses.iter().for_each(|used| textures.see(used.texture, used.metres * texels, is_before));
            }
        }
    }
}

//! What a scene in 3D holds in main memory, by kind, for the log. The memory of the card is listed by
//! [`CardMemory`](crate::render3d::memory::CardMemory).

use std::fmt;

use crate::render3d::memory::CardMemory;
use crate::render3d::{CookedTexture, RenderWorld3D};

/// Kinds and their bytes. A kind may be there more than once.
pub(super) type Held = Vec<(&'static str, u64)>;

/// The room a list has taken, used or not.
pub(super) fn room<T>(list: &Vec<T>) -> u64 {
    (list.capacity() * size_of::<T>()) as u64
}

pub(super) fn texels(texture: &CookedTexture) -> u64 {
    texture.mips.iter().map(room).sum()
}

/// Without its meshes and textures, which count where they come from.
pub(super) fn world(world: &RenderWorld3D) -> u64 {
    room(&world.instances)
        + room(&world.instance_materials)
        + room(&world.materials)
        + room(&world.lights)
        + room(&world.light_ids)
        + room(&world.moved)
        + world.grass.iter().map(|field| (field.samples.len() * 4 + field.under.len()) as u64).sum::<u64>()
}

/// Everything the program holds, next to what is known of it.
pub(super) struct Listed {
    pub kinds: Held,
    pub card: CardMemory,
}

impl fmt::Display for Listed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mb = |bytes: u64| bytes as f64 / 1e6;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(all) = memory_stats::memory_stats() {
            // Windows counts what lies on the card as private memory of the program too.
            let (private, card) = (all.virtual_mem as u64, if cfg!(windows) { self.card.reserved } else { 0 });
            writeln!(
                f,
                "Main memory: {:.0} MB private without the card's, {:.0} MB of all pages in use at the moment",
                mb(private.saturating_sub(card)),
                mb(all.physical_mem as u64)
            )?;
            if let Some(heap) = crate::graphics::Heap::now() {
                writeln!(f, "{:>8.1} MB in the heap, {:.1} with what is free in it", mb(heap.used), mb(heap.taken))?;
            }
        }
        let mut kinds: Held = vec![];
        for (kind, bytes) in &self.kinds {
            match kinds.iter_mut().find(|(known, _)| known == kind) {
                Some((_, sum)) => *sum += bytes,
                None => kinds.push((kind, *bytes)),
            }
        }
        kinds.sort_by_key(|(_, bytes)| std::cmp::Reverse(*bytes));
        for (kind, bytes) in kinds {
            writeln!(f, "{:>8.1} MB {kind}", mb(bytes))?;
        }
        write!(f, "{}", self.card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_are_summed_and_the_largest_comes_first() {
        let kinds = vec![("tables", 2_000_000), ("worlds", 5_000_000), ("tables", 4_500_000)];
        let text = Listed { kinds, card: CardMemory::default() }.to_string();
        let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what} is missing in {text}"));
        assert!(at("6.5 MB tables") < at("5.0 MB worlds"));
        assert!(at("5.0 MB worlds") < at("Card memory"));
    }
}

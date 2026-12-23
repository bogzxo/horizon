use std::collections::VecDeque;
use std::ops::Range;

use horizon_nanite::gpu::PAGE_WORDS;

use super::ranges::RangePool;

/// Pages of the heap that the coarsest levels of many meshes share. Such a level stays in the heap as long as its mesh
/// and is seldom larger than a kilobyte, so a page for each would be nearly empty.
#[derive(Default)]
pub struct SharedPages {
    /// Slots, and what is taken of each.
    pages: Vec<(u32, RangePool)>,
    /// Given back in that frame, which may still draw from it.
    cooling: VecDeque<(Place, u32)>,
}

/// Words of a shared page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    slot: u32,
    words: Range<u32>,
}

impl Place {
    /// Its first word in the heap.
    pub fn address(&self) -> u32 {
        self.slot * PAGE_WORDS + self.words.start
    }
}

impl SharedPages {
    pub fn count(&self) -> u32 {
        self.pages.len() as u32
    }

    /// A place for `words` words, of which a page has to have room for all. `claim` gives another slot when no page has
    /// room left, or `None` if there is none now.
    pub fn take(&mut self, words: u32, claim: impl FnOnce() -> Option<u32>) -> Option<Place> {
        debug_assert!((1..=PAGE_WORDS).contains(&words));
        for (slot, pool) in &mut self.pages {
            if let Some(words) = pool.take(words, PAGE_WORDS) {
                return Some(Place { slot: *slot, words });
            }
        }
        let slot = claim()?;
        self.pages.push((slot, RangePool::default()));
        let words = self.pages.last_mut()?.1.take(words, PAGE_WORDS)?;
        Some(Place { slot, words })
    }

    pub fn give_back(&mut self, place: Place, frame: u32) {
        self.cooling.push_back((place, frame));
    }

    /// Makes room of what was given back before `frame`. `release` gets the slots in which nothing is left.
    pub fn cool(&mut self, frame: u32, mut release: impl FnMut(u32)) {
        while self.cooling.front().is_some_and(|(_, given)| *given < frame) {
            let Some((place, _)) = self.cooling.pop_front() else { return };
            let Some(at) = self.pages.iter().position(|(slot, _)| *slot == place.slot) else { continue };
            self.pages[at].1.give_back(place.words);
            if self.pages[at].1.end() == 0 {
                release(self.pages.swap_remove(at).0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_levels_share_a_page_and_give_it_back_when_the_last_one_goes() {
        let mut shared = SharedPages::default();
        let mut slots = [7, 3].into_iter();
        let mut places: Vec<Place> = (0..200).map(|_| shared.take(200, || slots.next()).unwrap()).collect();
        assert_eq!(shared.count(), 2, "163 of them fit into a page");
        assert_eq!(places[0].address(), 7 * PAGE_WORDS);
        assert_eq!(places[199].address(), 3 * PAGE_WORDS + 36 * 200);
        let mut starts: Vec<u32> = places.iter().map(Place::address).collect();
        starts.sort_unstable();
        assert!(starts.windows(2).all(|pair| pair[1] - pair[0] >= 200), "no two of them touch");

        assert_eq!(shared.take(PAGE_WORDS, || None), None, "no slot is free, so it has to wait");
        shared.give_back(places.remove(5), 10);
        shared.cool(10, |_| panic!("the frame that gave it back may still draw from it"));
        assert_eq!(shared.take(200, || None).unwrap().address(), 3 * PAGE_WORDS + 37 * 200);
        shared.cool(11, |_| panic!("the page is still in use"));
        assert_eq!(shared.take(200, || None).unwrap().address(), 7 * PAGE_WORDS + 5 * 200);

        let mut released = vec![];
        places.drain(..162).for_each(|place| shared.give_back(place, 20));
        shared.give_back(Place { slot: 7, words: 1000..1200 }, 20);
        shared.cool(21, |slot| released.push(slot));
        assert_eq!((released, shared.count()), (vec![7], 1));
    }
}

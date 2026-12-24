//! Which pages are in the heap, which are on their way, and which have to go. It knows nothing of the GPU
//! or of files, so tests can drive it through any order of events.
//!
//! The rule everything here serves: **a page is resident only while every page it depends on is.** The
//! shader draws a group's children only when their page is there, and its parents otherwise, so with this
//! rule a missing page costs detail and never leaves a hole.

use std::collections::VecDeque;
use std::sync::Arc;

use horizon_nanite::format::parents_of;
use horizon_nanite::gpu::HMeshPage;

/// Pages on their way at once, from the start of the read until they are in the heap.
pub const MAX_READS: usize = 64;
/// Frames a page counts as in use after it was last seen. Its stamps come back a few frames late.
const KEEP_FRAMES: u32 = 8;
/// Frames after which a page that is still waiting for a slot is no longer wanted.
const WAIT_FRAMES: u32 = 120;

/// Frames after which nobody is expected to look at a page again, so that the heap doesn't grow to keep it.
const KEPT_FRAMES: u32 = 600;

/// Pages that leave in one frame when the heap has to get smaller, and how many of them may still be in the picture.
/// Coarser ones are drawn in their place.
const LEAVE: usize = 64;
const LEAVE_SEEN: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Absent,
    Reading,
    /// Read, and waiting for its parents or for a slot.
    Arrived,
    Resident {
        slot: u32,
    },
}

#[derive(Clone)]
struct Page {
    /// The caller's number of the mesh.
    mesh: u32,
    /// The page's number in its mesh.
    local: u32,
    /// All parents of the mesh, as virtual pages.
    parents: Arc<[u32]>,
    first_parent: u32,
    parent_count: u32,
    state: State,
    /// Tells this read from one for a page that had the same number before.
    ticket: u64,
    /// Last frame it was drawn or asked for.
    stamp: u32,
    /// Pages that depend on it and are resident or on their way. It can't go before they do.
    dependants: u32,
    /// Belongs to the coarsest level and stays as long as its mesh.
    pinned: bool,
    /// Will never be readable.
    broken: bool,
    failures: u32,
    retry_at: u32,
    mark: u64,
    /// While [`Residency::room`] counts: dependants that can't go.
    staying: u32,
}

impl Page {
    fn parents(&self) -> &[u32] {
        &self.parents[self.first_parent as usize..][..self.parent_count as usize]
    }

    /// Nobody has seen or wanted it for a while, and it may leave the heap.
    fn is_idle(&self, frame: u32) -> bool {
        !self.pinned && self.stamp.saturating_add(KEEP_FRAMES) < frame
    }
}

/// A page to read now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub page: u32,
    pub mesh: u32,
    pub local: u32,
    pub ticket: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The source gave an error. It may be there again later.
    Unreadable,
    /// The bytes are not the ones that were cooked.
    Damaged,
}

/// What has to happen on the GPU, in this order.
#[derive(Debug, PartialEq, Eq)]
pub enum Change<B> {
    /// The page's table entry becomes `NONE`.
    Clear { page: u32 },
    /// The block goes into the slot, and after it the slot into the page's table entry.
    Fill { page: u32, slot: u32, block: B },
    /// Nobody wants this block any more.
    Drop { block: B },
}

pub struct Residency<B> {
    pages: Vec<Option<Page>>,
    /// The page in each slot of the heap.
    slots: Vec<Option<u32>>,
    free: Vec<u32>,
    /// Slots whose table entry was cleared in that frame. They are free from the next one on.
    cooling: VecDeque<(u32, u32)>,
    /// Slots that hold no page of a mesh, see [`claim`](Self::claim).
    claimed: usize,
    arrived: Vec<(u32, B)>,
    spare: Vec<(u32, B)>,
    reads: usize,
    tickets: u64,
    marks: u64,
    missing: Vec<u32>,
    resident: u32,
    came: u64,
}

impl<B> Residency<B> {
    pub fn new(slots: u32) -> Self {
        Self {
            pages: vec![],
            slots: vec![None; slots as usize],
            free: (0..slots).rev().collect(),
            cooling: VecDeque::with_capacity(slots as usize),
            claimed: 0,
            arrived: Vec::with_capacity(MAX_READS),
            spare: Vec::with_capacity(MAX_READS),
            reads: 0,
            tickets: 0,
            marks: 0,
            missing: vec![],
            resident: 0,
            came: 0,
        }
    }

    /// Adds empty slots behind the others, up to `slots` in all.
    pub fn grow(&mut self, slots: u32) {
        let old = self.slots.len() as u32;
        self.slots.resize(slots.max(old) as usize, None);
        // The last one is taken first.
        self.free.splice(0..0, (old..slots).rev());
    }

    /// Makes it as small as `slots`, or as small as the slots allow that others have [claimed](Self::claim). Pages leave a
    /// few at a time, those nobody looks at first, and `None` says that there are still too many. Then all that are
    /// behind the new end move to free slots. Gives back the new number of slots, and each page that moves with the slot
    /// it had and the one it has now. The caller copies them into another heap, so slots that were just cleared are free.
    pub fn shrink(
        &mut self,
        slots: u32,
        frame: u32,
        mut change: impl FnMut(Change<B>),
    ) -> Option<(u32, Vec<[u32; 3]>)> {
        let mut empty = vec![false; self.slots.len()];
        for slot in self.free.iter().copied().chain(self.cooling.iter().map(|(slot, _)| *slot)) {
            empty[slot as usize] = true;
        }
        let claimed = |slot: usize| self.slots[slot].is_none() && !empty[slot];
        let end = (0..self.slots.len()).rev().find(|slot| claimed(*slot)).map_or(0, |last| last + 1).max(slots as usize);
        if end >= self.slots.len() {
            return None;
        }
        let mut seen = LEAVE_SEEN;
        for _ in 0..LEAVE {
            if self.resident as usize + self.claimed + self.reads <= end {
                break;
            }
            let idle = self.oldest(frame, false);
            seen -= usize::from(idle.is_none());
            let victim = idle.or_else(|| self.oldest(frame, true).filter(|_| seen > 0))?;
            if let State::Resident { slot } = self.state(victim) {
                empty[slot as usize] = true;
            }
            self.evict(victim, frame);
            change(Change::Clear { page: victim });
        }
        if self.resident as usize + self.claimed + self.reads > end {
            return None;
        }
        let mut free: Vec<u32> = (0..end as u32).rev().filter(|slot| empty[*slot as usize]).collect();
        let mut moved = vec![];
        for old in end..self.slots.len() {
            let Some(page) = self.slots[old] else { continue };
            // There is one for each, as they were counted above.
            let slot = free.pop()?;
            self.slots[slot as usize] = Some(page);
            if let Some(entry) = self.page_mut(page) {
                entry.state = State::Resident { slot };
            }
            moved.push([page, old as u32, slot]);
        }
        self.slots.truncate(end);
        self.cooling.clear();
        self.free = free;
        Some((end as u32, moved))
    }

    /// Slots that a scene of this kind needs: those of pages that have to stay or were in use within [`KEPT_FRAMES`],
    /// those that were claimed, and those that pages on their way will get.
    pub fn needed(&self, frame: u32) -> usize {
        let used =
            |page: &&u32| self.page(**page).is_some_and(|p| p.pinned || p.stamp.saturating_add(KEPT_FRAMES) >= frame);
        self.slots.iter().flatten().filter(used).count() + self.claimed + self.reads
    }

    pub fn resident_pages(&self) -> u32 {
        self.resident
    }

    fn page(&self, page: u32) -> Option<&Page> {
        self.pages.get(page as usize)?.as_ref()
    }
    fn page_mut(&mut self, page: u32) -> Option<&mut Page> {
        self.pages.get_mut(page as usize)?.as_mut()
    }
    fn state(&self, page: u32) -> State {
        self.page(page).map_or(State::Absent, |p| p.state)
    }

    pub fn is_reading(&self) -> bool {
        self.reads > 0
    }

    /// Pages that ever became resident.
    pub fn came(&self) -> u64 {
        self.came
    }

    pub fn is_resident(&self, page: u32) -> bool {
        matches!(self.state(page), State::Resident { .. })
    }
    /// It will never come.
    pub fn is_broken(&self, page: u32) -> bool {
        self.page(page).is_some_and(|p| p.broken)
    }

    /// Takes in the pages of a mesh, the first of which gets the virtual number `base`. `roots` are
    /// numbers in the mesh.
    pub fn register(&mut self, mesh: u32, base: u32, records: &[HMeshPage], parents: &[u32], roots: &[u32]) {
        let parents: Arc<[u32]> = parents.iter().map(|p| base + p).collect();
        let end = base as usize + records.len();
        if self.pages.len() < end {
            self.pages.resize_with(end, || None);
        }
        for (local, record) in records.iter().enumerate() {
            self.pages[base as usize + local] = Some(Page {
                mesh,
                local: local as u32,
                parents: parents.clone(),
                first_parent: parents_of(record).start as u32,
                parent_count: record.parent_count,
                state: State::Absent,
                ticket: 0,
                stamp: 0,
                dependants: 0,
                pinned: roots.contains(&(local as u32)),
                broken: false,
                failures: 0,
                retry_at: 0,
                mark: 0,
                staying: 0,
            });
        }
    }

    /// Forgets the pages of a mesh. Reads that are still running end up in [`finish`](Self::finish), which
    /// throws them away.
    pub fn unregister(&mut self, range: std::ops::Range<u32>, frame: u32, mut change: impl FnMut(Change<B>)) {
        while let Some(at) = self.arrived.iter().position(|(page, _)| range.contains(page)) {
            let (_, block) = self.arrived.swap_remove(at);
            self.reads -= 1;
            change(Change::Drop { block });
        }
        // Dependants all belong to the same mesh, so nobody is left who counts them.
        for page in range {
            if let Some(Page { state: State::Resident { slot }, .. }) = self.pages[page as usize].take() {
                self.vacate(slot, frame);
                change(Change::Clear { page });
            }
        }
    }

    /// A slot for something else than a page of a mesh, which keeps it until it is [released](Self::release). If none
    /// is free, one is cleared, and the next frame can have it.
    pub fn claim(&mut self, frame: u32, mut change: impl FnMut(Change<B>)) -> Option<u32> {
        self.cool(frame);
        let slot = self.free.pop();
        self.claimed += usize::from(slot.is_some());
        if slot.is_none()
            && self.cooling.is_empty()
            && let Some(victim) = self.oldest(frame, true)
        {
            self.evict(victim, frame);
            change(Change::Clear { page: victim });
        }
        slot
    }

    pub fn release(&mut self, slot: u32, frame: u32) {
        self.claimed -= 1;
        self.cooling.push_back((slot, frame));
    }

    /// Slots that were cleared before `frame` are free.
    fn cool(&mut self, frame: u32) {
        while let Some((slot, _)) = self.cooling.front().copied().filter(|(_, cleared)| *cleared < frame) {
            self.cooling.pop_front();
            self.free.push(slot);
        }
    }

    fn vacate(&mut self, slot: u32, frame: u32) {
        self.slots[slot as usize] = None;
        self.cooling.push_back((slot, frame));
        self.resident -= 1;
    }

    /// The GPU drew or wanted the page in that frame.
    pub fn stamp(&mut self, page: u32, frame: u32) {
        if let Some(page) = self.page_mut(page) {
            page.stamp = page.stamp.max(frame);
        }
    }

    /// Slots that are free, or could be made so without taking anything from the picture, and that no page
    /// on its way will need. A page that others depend on counts too if they all could go before it.
    pub fn room(&mut self, frame: u32) -> usize {
        self.marks += 1;
        let mark = self.marks;
        let mut idle = std::mem::take(&mut self.missing);
        idle.clear();
        idle.extend(self.slots.iter().flatten().copied().filter(|page| self.can_go(*page, frame, false)));
        let mut next = 0;
        while let Some(&page) = idle.get(next) {
            next += 1;
            let Some((first, count)) = self.page(page).map(|p| (p.first_parent, p.parent_count)) else { continue };
            for at in first..first + count {
                let parent = entry_parent(&self.pages, page, at);
                let Some(entry) = self.page_mut(parent) else { continue };
                if entry.mark != mark {
                    entry.mark = mark;
                    entry.staying = entry.dependants;
                }
                entry.staying -= 1;
                if entry.staying == 0 && entry.is_idle(frame) {
                    idle.push(parent);
                }
            }
        }
        let room = (self.free.len() + self.cooling.len() + idle.len()).saturating_sub(self.reads);
        self.missing = idle;
        room
    }

    fn can_go(&self, page: u32, frame: u32, forced: bool) -> bool {
        self.page(page).is_some_and(|p| p.dependants == 0 && (p.is_idle(frame) || forced && !p.pinned))
    }

    /// Starts to read a page, after those it depends on that aren't there either. `room` limits how many
    /// and goes down with each. Pinned pages always get their read, and later push others out.
    pub fn request(&mut self, page: u32, frame: u32, room: &mut usize, mut read: impl FnMut(Read)) {
        if self.page(page).is_none_or(|p| p.state != State::Absent) {
            return;
        }
        self.marks += 1;
        let mark = self.marks;
        let mut missing = std::mem::take(&mut self.missing);
        missing.clear();
        missing.push(page);
        let mut next = 0;
        let mut possible = true;
        while let Some(&page) = missing.get(next) {
            next += 1;
            let Some(entry) = self.page(page) else { continue };
            possible &= !entry.broken && entry.retry_at <= frame;
            for at in entry.first_parent..entry.first_parent + entry.parent_count {
                let parent = entry_parent(&self.pages, page, at);
                if let Some(parent_entry) = self.page_mut(parent)
                    && parent_entry.state == State::Absent
                    && parent_entry.mark != mark
                {
                    parent_entry.mark = mark;
                    missing.push(parent);
                }
            }
        }
        // Parents have lower numbers, so in rising order they come first.
        missing.sort_unstable();
        for &page in missing.iter().filter(|_| possible) {
            let pinned = self.page(page).is_some_and(|p| p.pinned);
            if self.reads >= MAX_READS || (!pinned && *room == 0) {
                break;
            }
            *room = room.saturating_sub(1);
            self.reads += 1;
            self.tickets += 1;
            let ticket = self.tickets;
            self.count_dependant(page, 1);
            if let Some(entry) = self.page_mut(page) {
                entry.state = State::Reading;
                entry.ticket = ticket;
                entry.stamp = entry.stamp.max(frame);
                read(Read { page, mesh: entry.mesh, local: entry.local, ticket });
            }
        }
        self.missing = missing;
    }

    /// Tells every parent of `page` that it came or went.
    fn count_dependant(&mut self, page: u32, change: i32) {
        let Some((first, count)) = self.page(page).map(|p| (p.first_parent, p.parent_count)) else { return };
        for at in first..first + count {
            let parent = entry_parent(&self.pages, page, at);
            if let Some(parent) = self.page_mut(parent) {
                parent.dependants = parent.dependants.wrapping_add_signed(change);
            }
        }
    }

    fn give_up(&mut self, page: u32) {
        self.count_dependant(page, -1);
        self.reads -= 1;
        if let Some(entry) = self.page_mut(page) {
            entry.state = State::Absent;
        }
    }

    /// A read has ended. Gives back the block if nobody wants it, and whether this is the first time that
    /// this page made trouble.
    pub fn finish(&mut self, page: u32, ticket: u64, block: B, fault: Option<Fault>, frame: u32) -> (Option<B>, bool) {
        let current = self.page_mut(page).filter(|p| p.state == State::Reading && p.ticket == ticket);
        let Some(entry) = current else {
            self.reads -= 1;
            return (Some(block), false);
        };
        let Some(fault) = fault else {
            entry.state = State::Arrived;
            entry.failures = 0;
            self.arrived.push((page, block));
            return (None, false);
        };
        let first = entry.failures == 0;
        entry.failures += 1;
        entry.broken = fault == Fault::Damaged;
        // Half a second, then longer and longer up to a quarter of a minute.
        entry.retry_at = frame.saturating_add(30 << entry.failures.min(5));
        self.give_up(page);
        (Some(block), first)
    }

    /// Puts what has arrived into free slots, at most `limit` pages, and clears slots for the rest. Call it
    /// once a frame.
    pub fn upload(&mut self, frame: u32, limit: usize, mut change: impl FnMut(Change<B>)) {
        self.cool(frame);
        let mut waiting = std::mem::replace(&mut self.arrived, std::mem::take(&mut self.spare));
        waiting.sort_unstable_by_key(|(page, _)| (!self.page(*page).is_some_and(|p| p.pinned), *page));
        let (mut filled, mut without_slot) = (0, 0);
        for (page, block) in waiting.drain(..) {
            let Some(entry) = self.page(page) else {
                self.reads -= 1;
                change(Change::Drop { block });
                continue;
            };
            let pinned = entry.pinned;
            let forgotten = !pinned && entry.stamp.saturating_add(WAIT_FRAMES) < frame;
            if forgotten || entry.parents().iter().any(|p| self.state(*p) == State::Absent) {
                self.give_up(page);
                change(Change::Drop { block });
                continue;
            }
            let ready = filled < limit && entry.parents().iter().all(|p| self.is_resident(*p));
            if !ready {
                self.arrived.push((page, block));
                continue;
            }
            let Some(slot) = self.free.pop() else {
                without_slot += 1;
                if without_slot > self.cooling.len()
                    && let Some(victim) = self.oldest(frame, pinned)
                {
                    self.evict(victim, frame);
                    change(Change::Clear { page: victim });
                }
                self.arrived.push((page, block));
                continue;
            };
            self.slots[slot as usize] = Some(page);
            self.reads -= 1;
            self.resident += 1;
            self.came += 1;
            filled += 1;
            if let Some(entry) = self.page_mut(page) {
                entry.state = State::Resident { slot };
                entry.stamp = entry.stamp.max(frame);
            }
            change(Change::Fill { page, slot, block });
        }
        self.spare = waiting;
    }

    /// The page that was out of use for longest.
    fn oldest(&self, frame: u32, forced: bool) -> Option<u32> {
        let candidates = self.slots.iter().flatten().copied().filter(|page| self.can_go(*page, frame, forced));
        candidates.min_by_key(|page| (self.page(*page).map_or(0, |p| p.stamp), *page))
    }

    fn evict(&mut self, page: u32, frame: u32) {
        let State::Resident { slot } = self.state(page) else { return };
        self.count_dependant(page, -1);
        self.vacate(slot, frame);
        if let Some(entry) = self.page_mut(page) {
            entry.state = State::Absent;
        }
    }
}

/// Entry `at` of the list of parents that `page` belongs to.
fn entry_parent(pages: &[Option<Page>], page: u32, at: u32) -> u32 {
    pages[page as usize].as_ref().map_or(page, |p| p.parents[at as usize])
}

#[cfg(test)]
mod tests {
    use horizon_nanite::gpu::NONE;

    use super::*;

    struct Random(u64);
    impl Random {
        fn below(&mut self, end: u32) -> u32 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            ((self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 32) % u64::from(end)) as u32
        }
    }

    fn records(parents: &[&[u32]]) -> (Vec<HMeshPage>, Vec<u32>) {
        let mut list = vec![];
        let pages = parents
            .iter()
            .map(|parents| {
                let first_parent = list.len() as u32;
                list.extend_from_slice(parents);
                HMeshPage { first_parent, parent_count: parents.len() as u32, ..bytemuck::Zeroable::zeroed() }
            })
            .collect();
        (pages, list)
    }

    /// What the shader sees: a table of slots, and what is in each slot. A change that the GPU could not
    /// follow, or a state it could draw a hole with, fails here.
    struct Gpu {
        table: Vec<u32>,
        heap: Vec<u32>,
        cleared: Vec<u32>,
        parents: Vec<Vec<u32>>,
    }

    impl Gpu {
        fn apply(&mut self, frame: u32, change: Change<u32>) {
            match change {
                Change::Clear { page } => {
                    let slot = std::mem::replace(&mut self.table[page as usize], NONE);
                    assert_ne!(slot, NONE, "page {page} was resident");
                    self.cleared[slot as usize] = frame;
                }
                Change::Fill { page, slot, block } => {
                    assert_eq!(block, page, "the block holds this page");
                    assert!(!self.table.contains(&slot), "slot {slot} is still in the table");
                    let cleared = self.cleared[slot as usize];
                    assert!(cleared == 0 || cleared < frame, "a frame passes before a slot is used again");
                    self.heap[slot as usize] = page;
                    self.table[page as usize] = slot;
                }
                Change::Drop { .. } => {}
            }
        }
        fn check(&self) {
            for (page, slot) in self.table.iter().enumerate().filter(|(_, slot)| **slot != NONE) {
                assert_eq!(self.heap[*slot as usize], page as u32);
                for parent in &self.parents[page] {
                    assert_ne!(self.table[*parent as usize], NONE, "page {page} is there without page {parent}");
                }
            }
        }
    }

    #[test]
    fn residency_is_closed_upwards() {
        let mut random = Random(0x1234_5678_9abc_def1);
        let (mut fills, mut clears, mut faults, mut moves) = (0, 0, 0, 0);
        for order in 0..10_000u32 {
            // Two meshes of up to 20 pages with any parents that come before them.
            let mut gpu = Gpu { table: vec![], heap: vec![], cleared: vec![], parents: vec![] };
            let mut slots = 3 + random.below(12);
            let mut residency = Residency::new(slots);
            (gpu.heap, gpu.cleared) = (vec![NONE; slots as usize], vec![0; slots as usize]);
            for mesh in 0..2 {
                let base = gpu.table.len() as u32;
                let parents: Vec<Vec<u32>> = (0..1 + random.below(20))
                    .map(|page| (0..page.min(random.below(4))).map(|_| random.below(page)).collect())
                    .collect();
                let (pages, list) = records(&parents.iter().map(Vec::as_slice).collect::<Vec<_>>());
                residency.register(mesh, base, &pages, &list, &[0]);
                gpu.table.resize(gpu.table.len() + pages.len(), NONE);
                gpu.parents.extend(parents.iter().map(|p| p.iter().map(|p| base + p).collect::<Vec<_>>()));
            }
            let pages = gpu.table.len() as u32;
            let mut reading: Vec<Read> = vec![];
            let mut claimed: Vec<u32> = vec![];
            let mut frame = 1;
            for _ in 0..30 {
                frame += 1 + random.below(2) * random.below(12);
                for _ in 0..random.below(4) {
                    let mut room = residency.room(frame);
                    residency.request(random.below(pages), frame, &mut room, |read| reading.push(read));
                    residency.stamp(random.below(pages), frame);
                }
                // Reads end in any order, and some fail.
                for _ in 0..random.below(5).min(reading.len() as u32) {
                    let read = reading.swap_remove(random.below(reading.len() as u32) as usize);
                    let fault = match random.below(12) {
                        0 => Some(Fault::Damaged),
                        1 => Some(Fault::Unreadable),
                        _ => None,
                    };
                    faults += u32::from(fault.is_some());
                    residency.finish(read.page, read.ticket, read.page, fault, frame);
                }
                // Somebody else takes a slot now and then, and gives it back later.
                if claimed.len() < 2 && random.below(8) == 0 {
                    let slot = residency.claim(frame, |change| gpu.apply(frame, change));
                    assert!(slot.is_none_or(|slot| !gpu.table.contains(&slot) && !claimed.contains(&slot)));
                    claimed.extend(slot);
                } else if random.below(8) == 0
                    && let Some(slot) = claimed.pop()
                {
                    residency.release(slot, frame);
                    gpu.cleared[slot as usize] = frame;
                }
                residency.upload(frame, 1 + random.below(4) as usize, |change| {
                    match change {
                        Change::Fill { slot, .. } => {
                            assert!(!claimed.contains(&slot), "slot {slot} belongs to somebody else");
                            fills += 1;
                        }
                        Change::Clear { .. } => clears += 1,
                        Change::Drop { .. } => {}
                    }
                    gpu.apply(frame, change);
                    // Not only at the end of a frame, but after every single write.
                    gpu.check();
                });
                if random.below(6) == 0 {
                    // As small as the two that have to stay, or as large as it was at most.
                    let wanted = 2 + random.below(slots);
                    if let Some((left, moved)) = residency.shrink(wanted, frame, |change| gpu.apply(frame, change)) {
                        assert!(left >= wanted && left < slots && claimed.iter().all(|slot| *slot < left));
                        for [page, old, new] in moved {
                            assert!(old >= left && new < left && !claimed.contains(&new) && !gpu.table.contains(&new));
                            assert_eq!(std::mem::replace(&mut gpu.table[page as usize], new), old);
                            gpu.heap[new as usize] = page;
                            moves += 1;
                        }
                        slots = left;
                        gpu.heap.truncate(slots as usize);
                        // It is another heap, which no earlier frame draws from.
                        gpu.cleared = vec![0; slots as usize];
                    }
                    gpu.check();
                } else if random.below(20) == 0 {
                    slots += 1 + random.below(4);
                    residency.grow(slots);
                    gpu.heap.resize(slots as usize, NONE);
                    gpu.cleared.resize(slots as usize, 0);
                }
                assert_eq!(residency.resident_pages() as usize, gpu.table.iter().filter(|s| **s != NONE).count());
                let slots_used = residency.resident_pages() as usize + claimed.len();
                assert_eq!(residency.free.len() + residency.cooling.len() + slots_used, slots as usize, "no slot is lost");
            }
            if order % 4 == 0 {
                // A mesh that goes while its pages are still being read leaves nothing behind.
                residency.unregister(0..pages, frame, |change| gpu.apply(frame, change));
                for read in reading.drain(..) {
                    assert!(residency.finish(read.page, read.ticket, read.page, None, frame).0.is_some());
                }
                claimed.drain(..).for_each(|slot| residency.release(slot, frame));
                residency.upload(frame + 1, 1, |_| panic!("nothing is left to do"));
                assert_eq!((residency.reads, residency.resident, residency.free.len()), (0, 0, slots as usize));
            }
        }
        println!("{fills} fills, {clears} clears, {faults} faults, {moves} moves");
        assert!(fills > 50_000 && clears > 10_000 && faults > 5_000 && moves > 1_000, "{fills} {clears} {faults} {moves}");
    }

    fn load(residency: &mut Residency<u32>, page: u32, frame: u32) {
        let mut reads = vec![];
        residency.request(page, frame, &mut MAX_READS.clone(), |read| reads.push(read));
        for read in reads {
            residency.finish(read.page, read.ticket, read.page, None, frame);
        }
    }

    fn upload(residency: &mut Residency<u32>, frame: u32) -> Vec<Change<u32>> {
        let mut changes = vec![];
        residency.upload(frame, 32, |change| changes.push(change));
        changes
    }

    #[test]
    fn slot_reuse_waits_a_frame() {
        let (pages, parents) = records(&[&[], &[0], &[0]]);
        let mut residency = Residency::new(2);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 1, 1);
        assert_eq!(
            upload(&mut residency, 1),
            [Change::Fill { page: 0, slot: 0, block: 0 }, Change::Fill { page: 1, slot: 1, block: 1 }]
        );
        load(&mut residency, 2, 20);
        // Page 0 is needed by both, so page 1 goes, though nobody used page 0 since either.
        assert_eq!(upload(&mut residency, 20), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 20), [], "the frame that cleared it can still draw from the slot");
        assert_eq!(upload(&mut residency, 21), [Change::Fill { page: 2, slot: 1, block: 2 }]);
    }

    #[test]
    fn a_page_in_use_is_not_thrown_out_for_detail_but_for_a_coarse_level() {
        let (pages, parents) = records(&[&[], &[0]]);
        let mut residency = Residency::new(2);
        residency.register(0, 0, &pages, &parents, &[0]);
        residency.register(1, 2, &pages, &parents, &[0]);
        load(&mut residency, 1, 1);
        upload(&mut residency, 1);
        residency.stamp(1, 30);
        assert_eq!(residency.room(31), 0);
        load(&mut residency, 2, 31);
        assert_eq!(upload(&mut residency, 31), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 32), [Change::Fill { page: 2, slot: 1, block: 2 }]);
        // Now both slots hold a coarsest level, and nothing can push those out.
        load(&mut residency, 3, 500);
        assert_eq!(upload(&mut residency, 500), []);
        assert_eq!(upload(&mut residency, 900), [Change::Drop { block: 3 }]);
    }

    #[test]
    fn a_claimed_slot_is_nobody_elses_until_it_is_released() {
        let (pages, parents) = records(&[&[], &[], &[]]);
        let mut residency = Residency::new(2);
        residency.register(0, 0, &pages, &parents, &[]);
        load(&mut residency, 0, 1);
        load(&mut residency, 1, 1);
        assert_eq!(upload(&mut residency, 1).len(), 2);
        // Page 1 is in use, and what claims the slot can't do without it, so the other one goes and not at once.
        residency.stamp(1, 30);
        let mut changes = vec![];
        assert_eq!(residency.claim(30, |change| changes.push(change)), None);
        assert_eq!(residency.claim(30, |change| changes.push(change)), None);
        assert_eq!(changes, [Change::Clear { page: 0 }], "one is enough");
        assert_eq!(residency.claim(31, |_| panic!("a slot is free")), Some(0));
        assert_eq!((residency.needed(31), residency.room(31)), (2, 0));

        // The rest gets along with the other slot.
        load(&mut residency, 2, 60);
        assert_eq!(upload(&mut residency, 60), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 61), [Change::Fill { page: 2, slot: 1, block: 2 }]);
        residency.release(0, 61);
        load(&mut residency, 1, 61);
        assert_eq!(upload(&mut residency, 61), [], "the frame that released it can still draw from it");
        assert_eq!(upload(&mut residency, 62), [Change::Fill { page: 1, slot: 0, block: 1 }]);
    }

    #[test]
    fn a_chain_of_pages_that_nobody_uses_is_room_as_a_whole() {
        // 0 is the coarsest level. 1, 2 and 3 are a chain, and 4 hangs on 1 as well.
        let (pages, parents) = records(&[&[], &[0], &[1], &[1, 2], &[1]]);
        let mut residency = Residency::new(6);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 3, 1);
        load(&mut residency, 4, 1);
        assert_eq!(upload(&mut residency, 1).len(), 5);
        assert_eq!(residency.room(5), 1, "all of them were used a moment ago, and one slot is free");
        assert_eq!(residency.room(20), 5);
        // 3 is in use, so what it depends on stays too.
        residency.stamp(3, 20);
        assert_eq!(residency.room(20), 2);
        // 2 is in use and 3 isn't.
        let mut residency = Residency::new(5);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 3, 1);
        load(&mut residency, 4, 1);
        upload(&mut residency, 1);
        residency.stamp(2, 20);
        assert_eq!(residency.room(20), 2);
    }

    #[test]
    fn a_page_that_cannot_be_read_is_tried_again_later_and_a_damaged_one_never() {
        let (pages, parents) = records(&[&[], &[0]]);
        let mut residency = Residency::new(4);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 0, 1);
        upload(&mut residency, 1);
        let mut ask = |frame, fault| {
            let mut asked = None;
            residency.request(1, frame, &mut 1, |read| asked = Some(read));
            asked.map(|read| residency.finish(read.page, read.ticket, 1, Some(fault), frame).1)
        };
        assert_eq!(ask(10, Fault::Unreadable), Some(true));
        assert_eq!(ask(11, Fault::Unreadable), None);
        assert_eq!(ask(100, Fault::Unreadable), Some(false), "one message is enough");
        assert_eq!(ask(1_000, Fault::Damaged), Some(false));
        assert_eq!(ask(100_000, Fault::Damaged), None);
    }
}

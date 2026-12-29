//! Which pages are in the heap, which are on their way, and which have to go. It knows nothing of the GPU
//! or of files, so tests can drive it through any order of events.
//!
//! The rule everything here serves: **a page is resident only while every page it depends on is.** The
//! shader draws a group's children only when their page is there, and its parents otherwise, so with this
//! rule a missing page costs detail and never leaves a hole.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};
use std::sync::Arc;

use horizon_nanite::format::parents_of;
use horizon_nanite::gpu::{HMeshPage, PAGE_WORDS};

/// Pages on their way at once, from the start of the read until they are in the heap.
pub const MAX_READS: usize = 64;
/// The same while something covers the picture, where a frame that takes longer disturbs nobody.
pub const MAX_READS_COVERED: usize = 256;
/// Frames a page counts as in use after it was last seen. Its stamps come back a few frames late.
const KEEP_FRAMES: u32 = 8;
/// Frames after which a page that is still waiting for a slot is no longer wanted.
const WAIT_FRAMES: u32 = 120;

/// A page that is asked for again within so many frames after it was thrown out would have been needed all the time.
const AGAIN_FRAMES: u32 = 64;

/// Frames after which nobody is expected to look at a page again, so that the heap doesn't grow to keep it.
const KEPT_FRAMES: u32 = 600;

/// Pages that leave in one frame when the heap has to get smaller, and how many of them may still be in the picture.
/// Coarser ones are drawn in their place.
const LEAVE: usize = 64;
const LEAVE_SEEN: usize = 5;

/// A place in the heap is counted in eighths of a slot. A page that fills no more than an eighth, a quarter or a half of its
/// slot shares the slot with others of its kind, and lies on a multiple of its own size there.
pub const EIGHTHS: u32 = 8;
/// Whole pages, halves, quarters and eighths.
const KINDS: usize = 4;

/// In how many parts a slot is split for a page that uses so many bytes.
fn parts_for(bytes: u32) -> u32 {
    let words = (bytes / 4).max(1);
    if words > PAGE_WORDS { 1 } else { (PAGE_WORDS / words.next_power_of_two()).min(EIGHTHS) }
}

const fn kind_of(parts: u32) -> usize {
    parts.trailing_zeros() as usize
}

/// Nothing lies there.
const EMPTY: u32 = u32::MAX;
/// What lay there is out of the table, but the frame that took it out may still draw from it.
const COOLING: u32 = u32::MAX - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slot {
    Free,
    /// By somebody else, see [`Residency::claim`].
    Claimed,
    /// So many parts, and the page in each of them, [`EMPTY`] or [`COOLING`].
    Split { parts: u32, held: [u32; EIGHTHS as usize] },
}

impl Slot {
    fn pages(&self) -> impl Iterator<Item = u32> + '_ {
        let held = if let Self::Split { parts, held } = self { &held[..*parts as usize] } else { &[] };
        held.iter().copied().filter(|page| *page < COOLING)
    }
}

/// What the heap has room for: slots, and parts of slots that are split already.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub slots: usize,
    parts: [usize; KINDS],
}

impl Room {
    /// Takes the place of a page away, if there is one.
    fn take(&mut self, parts: u32) -> bool {
        let part = &mut self.parts[kind_of(parts)];
        if *part > 0 {
            *part -= 1;
        } else if self.slots > 0 {
            self.slots -= 1;
            *part += parts as usize - 1;
        } else {
            return false;
        }
        true
    }

    /// The same without so many slots.
    pub fn without(self, slots: usize) -> Self {
        Self { slots: self.slots.saturating_sub(slots), ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Absent,
    Reading,
    /// Read, and waiting for its parents or for a slot.
    Arrived,
    /// At so many eighths of a slot from the start of the heap.
    Resident {
        at: u32,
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
    /// Bytes it uses, and in how many parts a slot is split that has it.
    bytes: u32,
    parts: u32,
    state: State,
    /// Tells this read from one for a page that had the same number before.
    ticket: u64,
    /// Last frame it was drawn or asked for.
    stamp: u32,
    /// When it was thrown out to make room, `None` if it never was.
    thrown_out: Option<u32>,
    /// Pages that depend on it and are resident or on their way. It can't go before they do.
    dependants: u32,
    /// Belongs to the coarsest level and stays as long as its mesh.
    pinned: bool,
    /// It has an entry in [`Residency::leaves`].
    listed: bool,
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
    /// So many bytes of the block go to a place in the heap, and after them the place into the page's table entry. It is
    /// counted in [`EIGHTHS`] of a slot.
    Fill { mesh: u32, page: u32, at: u32, bytes: u32, block: B },
    /// Nobody wants this block any more.
    Drop { block: B },
}

/// How the heap got smaller. The caller copies what moves into another one, so slots that were just cleared are free.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Shrunk {
    /// The new number of slots.
    pub slots: u32,
    /// Slots that move as a whole, with the number they had and the one they have now.
    pub moved: Vec<[u32; 2]>,
    /// The pages in them, and where each is now, in [`EIGHTHS`] of a slot.
    pub pages: Vec<[u32; 2]>,
}

pub struct Residency<B> {
    pages: Vec<Option<Page>>,
    slots: Vec<Slot>,
    /// Slots with nothing in them.
    free: Vec<u32>,
    /// Empty parts of slots that also hold something, by kind, in eighths of a slot from the start of the heap.
    open: [Vec<u32>; KINDS],
    /// Places whose table entry was cleared in that frame, counted the same way. They are free from the next one on.
    cooling: VecDeque<(u32, u32)>,
    /// Pages that are being read or wait for a place, by kind.
    coming: [usize; KINDS],
    /// Whether small pages share slots.
    pub shares: bool,
    /// [`MAX_READS`] or [`MAX_READS_COVERED`].
    pub most_reads: usize,
    /// The resident pages that no other depends on, by kind, those first that were last seen longest ago. The frame in
    /// an entry is brought up to date only when the entry is looked at, so a page may have been seen since, but never
    /// earlier. An entry may also be of a page that has gone or that others depend on again.
    leaves: [BinaryHeap<Reverse<(u32, u32)>>; KINDS],
    /// For [`room`](Self::room): how many pages of each slot may go.
    leaving: Vec<u8>,
    arrived: Vec<(u32, B)>,
    spare: Vec<(u32, B)>,
    reads: usize,
    tickets: u64,
    marks: u64,
    missing: Vec<u32>,
    resident: u32,
    came: u64,
    /// See [`again`](Self::again).
    again: u32,
}

impl<B> Residency<B> {
    pub fn new(slots: u32) -> Self {
        Self {
            pages: vec![],
            slots: vec![Slot::Free; slots as usize],
            free: (0..slots).rev().collect(),
            open: Default::default(),
            cooling: VecDeque::with_capacity(slots as usize),
            coming: [0; KINDS],
            shares: false,
            most_reads: MAX_READS,
            leaves: Default::default(),
            leaving: vec![],
            arrived: Vec::with_capacity(MAX_READS),
            spare: Vec::with_capacity(MAX_READS),
            reads: 0,
            tickets: 0,
            marks: 0,
            missing: vec![],
            resident: 0,
            came: 0,
            again: 0,
        }
    }

    /// How often a page was asked for since the last time that had been thrown out just before. Then more is in use by turns than
    /// there is room for, though at any one moment there is some.
    pub fn again(&mut self) -> u32 {
        std::mem::take(&mut self.again)
    }

    /// Adds empty slots behind the others, up to `slots` in all.
    pub fn grow(&mut self, slots: u32) {
        let old = self.slots.len() as u32;
        self.slots.resize(slots.max(old) as usize, Slot::Free);
        // The last one is taken first.
        self.free.splice(0..0, (old..slots).rev());
    }

    /// Makes it as small as `slots`, or as small as the slots allow that others have [claimed](Self::claim). Pages leave a
    /// few at a time, those nobody looks at first, and `None` says that there are still too many. Then all that are
    /// behind the new end move to free slots.
    pub fn shrink(&mut self, slots: u32, frame: u32, mut change: impl FnMut(Change<B>)) -> Option<Shrunk> {
        let last = self.slots.iter().rposition(|slot| *slot == Slot::Claimed);
        let end = last.map_or(0, |last| last + 1).max(slots as usize);
        if end >= self.slots.len() {
            return None;
        }
        let mut seen = LEAVE_SEEN;
        for _ in 0..LEAVE {
            if self.used_slots() + self.reads <= end {
                break;
            }
            let idle = self.oldest(frame, false);
            seen -= usize::from(idle.is_none());
            let (_, victim) = idle.or_else(|| self.oldest(frame, true).filter(|_| seen > 0))?;
            self.evict(victim, frame);
            change(Change::Clear { page: victim });
        }
        if self.used_slots() + self.reads > end {
            return None;
        }
        // Nothing draws from the new heap yet, so what is cooling is free in it.
        self.cool(u32::MAX);
        self.free.retain(|slot| (*slot as usize) < end);
        self.free.sort_unstable_by(|a, b| b.cmp(a));
        let mut shrunk = Shrunk { slots: end as u32, ..Default::default() };
        for old in end..self.slots.len() {
            let content = self.slots[old];
            if content == Slot::Free {
                continue;
            }
            // There is one for each, as they were counted above.
            let slot = self.free.pop()?;
            self.slots[slot as usize] = content;
            shrunk.moved.push([old as u32, slot]);
            let Slot::Split { parts, held } = content else { continue };
            for (part, page) in (0..parts).zip(held) {
                let at = slot * EIGHTHS + part * (EIGHTHS / parts);
                if let Some(entry) = self.page_mut(page) {
                    entry.state = State::Resident { at };
                    shrunk.pages.push([page, at]);
                }
            }
            let own = old as u32 * EIGHTHS..(old as u32 + 1) * EIGHTHS;
            for at in self.open[kind_of(parts)].iter_mut().filter(|at| own.contains(at)) {
                *at = *at - own.start + slot * EIGHTHS;
            }
        }
        self.slots.truncate(end);
        Some(shrunk)
    }

    /// Bytes of its own lists. The lists of parents are the meshes' own, once more.
    pub fn held(&self) -> u64 {
        let leaves: usize = self.leaves.iter().map(|leaves| leaves.capacity() * size_of::<Reverse<(u32, u32)>>()).sum();
        (self.pages.capacity() * size_of::<Option<Page>>() + self.slots.capacity() * size_of::<Slot>() + leaves) as u64
    }

    /// Slots with something in them that can still be drawn in the next frame.
    fn used_slots(&self) -> usize {
        let used = |slot: &&Slot| **slot == Slot::Claimed || slot.pages().next().is_some();
        self.slots.iter().filter(used).count()
    }

    /// Slots that a scene of this kind needs: those of pages that have to stay or were in use within [`KEPT_FRAMES`],
    /// those that were claimed, and those that pages on their way will get.
    /// The exact number matters only above `enough`.
    pub fn needed(&self, frame: u32, enough: usize) -> usize {
        let most = self.slots.len() - self.free.len() + self.reads;
        if most <= enough {
            return most;
        }
        let used = |page: u32| self.page(page).is_some_and(|p| p.pinned || p.stamp.saturating_add(KEPT_FRAMES) >= frame);
        let is_needed = |slot: &&Slot| **slot == Slot::Claimed || slot.pages().any(used);
        self.slots.iter().filter(is_needed).count() + self.reads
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
    pub(super) fn last_eviction(&self, page: u32) -> Option<u32> {
        self.page(page)?.thrown_out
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
                bytes: record.bytes,
                parts: if self.shares { parts_for(record.bytes) } else { 1 },
                state: State::Absent,
                ticket: 0,
                stamp: 0,
                dependants: 0,
                pinned: roots.contains(&(local as u32)),
                listed: false,
                broken: false,
                failures: 0,
                retry_at: 0,
                thrown_out: None,
                mark: 0,
                staying: 0,
            });
        }
    }

    /// Forgets the pages of a mesh. Reads that are still running end up in [`finish`](Self::finish), which
    /// throws them away.
    pub fn unregister(&mut self, range: std::ops::Range<u32>, frame: u32, mut change: impl FnMut(Change<B>)) {
        while let Some(at) = self.arrived.iter().position(|(page, _)| range.contains(page)) {
            let (page, block) = self.arrived.swap_remove(at);
            self.reads -= 1;
            self.is_coming(page, -1);
            change(Change::Drop { block });
        }
        // Dependants all belong to the same mesh, so nobody is left who counts them.
        for page in range {
            match self.state(page) {
                State::Resident { at } => {
                    self.vacate(at, frame);
                    change(Change::Clear { page });
                }
                State::Reading => self.is_coming(page, -1),
                State::Absent | State::Arrived => {}
            }
            self.pages[page as usize] = None;
        }
        // The entries of these pages are still in the lists. Before too many of them come together, the lists are made anew.
        if self.leaves.iter().map(BinaryHeap::len).sum::<usize>() > 2 * self.resident as usize + 1024 {
            self.leaves.iter_mut().for_each(BinaryHeap::clear);
            for at in 0..self.slots.len() {
                let slot = self.slots[at];
                for page in slot.pages() {
                    if let Some(entry) = self.page_mut(page) {
                        entry.listed = false;
                    }
                    self.list(page);
                }
            }
        }
    }

    /// Takes a resident page into [`leaves`](Self::leaves) if no other depends on it.
    fn list(&mut self, page: u32) {
        let Some(entry) = self.page_mut(page) else { return };
        let is_leaf = matches!(entry.state, State::Resident { .. }) && entry.dependants == 0 && !entry.pinned;
        if is_leaf && !entry.listed {
            entry.listed = true;
            let (kind, stamp) = (kind_of(entry.parts), entry.stamp);
            self.leaves[kind].push(Reverse((stamp, page)));
        }
    }

    /// Counts a page that is on its way, or takes it out of the count.
    fn is_coming(&mut self, page: u32, change: isize) {
        let Some(parts) = self.page(page).map(|p| p.parts) else { return };
        let coming = &mut self.coming[kind_of(parts)];
        *coming = coming.saturating_add_signed(change);
    }

    /// A slot for something else than a page of a mesh, which keeps it until it is [released](Self::release). If none
    /// is free, one is cleared, and the next frame can have it.
    pub fn claim(&mut self, frame: u32, mut change: impl FnMut(Change<B>)) -> Option<u32> {
        self.cool(frame);
        let slot = self.free.pop();
        if let Some(slot) = slot {
            self.slots[slot as usize] = Slot::Claimed;
        } else if self.cooling.is_empty() {
            self.make_place(1, frame, true, &mut change);
        }
        slot
    }

    pub fn release(&mut self, slot: u32, frame: u32) {
        let mut held = [EMPTY; EIGHTHS as usize];
        held[0] = COOLING;
        self.slots[slot as usize] = Slot::Split { parts: 1, held };
        self.cooling.push_back((slot * EIGHTHS, frame));
    }

    /// Places that were cleared before `frame` are free.
    fn cool(&mut self, frame: u32) {
        while let Some((at, _)) = self.cooling.front().copied().filter(|(_, cleared)| *cleared < frame) {
            self.cooling.pop_front();
            let slot = at / EIGHTHS;
            let Slot::Split { parts, held } = &mut self.slots[slot as usize] else { continue };
            held[(at % EIGHTHS * *parts / EIGHTHS) as usize] = EMPTY;
            let open = &mut self.open[kind_of(*parts)];
            if held.iter().all(|page| *page == EMPTY) {
                open.retain(|at| at / EIGHTHS != slot);
                self.slots[slot as usize] = Slot::Free;
                self.free.push(slot);
            } else {
                open.push(at);
            }
        }
    }

    /// Puts a page into an empty part of a slot, or into an empty slot. `None` if there is neither.
    fn put(&mut self, page: u32, parts: u32) -> Option<u32> {
        let open = &mut self.open[kind_of(parts)];
        let at = open.pop().or_else(|| {
            let slot = self.free.pop()?;
            self.slots[slot as usize] = Slot::Split { parts, held: [EMPTY; EIGHTHS as usize] };
            // The first of them is taken first.
            open.extend((1..parts).rev().map(|part| slot * EIGHTHS + part * (EIGHTHS / parts)));
            Some(slot * EIGHTHS)
        })?;
        if let Slot::Split { held, .. } = &mut self.slots[(at / EIGHTHS) as usize] {
            held[(at % EIGHTHS * parts / EIGHTHS) as usize] = page;
        }
        Some(at)
    }

    fn vacate(&mut self, at: u32, frame: u32) {
        if let Slot::Split { parts, held } = &mut self.slots[(at / EIGHTHS) as usize] {
            held[(at % EIGHTHS * *parts / EIGHTHS) as usize] = COOLING;
        }
        self.cooling.push_back((at, frame));
        self.resident -= 1;
    }

    /// Clears a place for a page of this kind, if nothing is lost by it or `forced` says that it has to be.
    fn make_place(&mut self, parts: u32, frame: u32, forced: bool, change: &mut impl FnMut(Change<B>)) {
        let Some((_, oldest)) = self.oldest(frame, forced) else { return };
        // One of the same size is enough for a small page. Otherwise it takes a slot from which all can go.
        let beside = self.oldest_of(kind_of(parts), frame, forced);
        let stamp = |page: u32| self.page(page).map_or(0, |p| p.stamp);
        let can_go = |page: u32| self.can_go(page, frame, forced);
        let victims: Vec<u32> = beside.map(|(_, page)| vec![page]).unwrap_or_else(|| {
            let whole = self.slots.iter().filter(|slot| slot.pages().next().is_some() && slot.pages().all(can_go));
            let whole = whole.min_by_key(|slot| (slot.pages().map(stamp).max(), slot.pages().min()));
            // Where one page depends on another in the same slot, they go one after the other.
            whole.map_or_else(|| vec![oldest], |slot| slot.pages().collect())
        });
        for page in victims {
            self.evict(page, frame);
            change(Change::Clear { page });
        }
    }

    /// The GPU drew or wanted the page in that frame.
    pub fn stamp(&mut self, page: u32, frame: u32) {
        if let Some(page) = self.page_mut(page) {
            page.stamp = page.stamp.max(frame);
        }
    }

    /// Whether there is an empty slot for every read that could start now, so that nobody has to count the [room](Self::room).
    pub fn has_plenty(&self) -> Option<Room> {
        (self.free.len() >= self.most_reads).then(|| Room { slots: self.free.len(), ..Default::default() })
    }

    /// Places that are free, or could be made so without taking anything from the picture, and that no page
    /// on its way will need. A page that others depend on counts too if they all could go before it.
    pub fn room(&mut self, frame: u32) -> Room {
        self.marks += 1;
        let mark = self.marks;
        let mut idle = std::mem::take(&mut self.missing);
        idle.clear();
        idle.extend(self.slots.iter().flat_map(Slot::pages).filter(|page| self.can_go(*page, frame, false)));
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
        let mut leaving = std::mem::take(&mut self.leaving);
        leaving.clear();
        leaving.resize(self.slots.len(), 0);
        for page in idle.drain(..) {
            if let State::Resident { at } = self.state(page) {
                leaving[(at / EIGHTHS) as usize] += 1;
            }
        }
        self.missing = idle;
        let mut room = Room::default();
        for (slot, leaving) in self.slots.iter().zip(&leaving) {
            let stay = slot.pages().count() - usize::from(*leaving);
            match slot {
                Slot::Claimed => {}
                Slot::Split { parts, .. } if stay > 0 => room.parts[kind_of(*parts)] += *parts as usize - stay,
                _ => room.slots += 1,
            }
        }
        self.leaving = leaving;
        for (kind, coming) in self.coming.iter().enumerate() {
            for _ in 0..*coming {
                room.take(1 << kind);
            }
        }
        room
    }

    fn can_go(&self, page: u32, frame: u32, forced: bool) -> bool {
        self.page(page).is_some_and(|p| p.dependants == 0 && (p.is_idle(frame) || forced && !p.pinned))
    }

    /// Starts to read a page, after those it depends on that aren't there either. `room` limits how many
    /// and goes down with each. Pinned pages always get their read, and later push others out.
    pub fn request(&mut self, page: u32, frame: u32, room: &mut Room, mut read: impl FnMut(Read)) {
        let Some(entry) = self.page(page).filter(|p| p.state == State::Absent) else { return };
        self.again += u32::from(entry.thrown_out.is_some_and(|then| then.saturating_add(AGAIN_FRAMES) >= frame));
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
            let Some((pinned, parts)) = self.page(page).map(|p| (p.pinned, p.parts)) else { break };
            if self.reads >= self.most_reads || !room.take(parts) && !pinned {
                break;
            }
            self.reads += 1;
            self.is_coming(page, 1);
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
            if let Some(entry) = self.page_mut(parent) {
                entry.dependants = entry.dependants.wrapping_add_signed(change);
                self.list(parent);
            }
        }
    }

    fn give_up(&mut self, page: u32) {
        self.count_dependant(page, -1);
        self.reads -= 1;
        self.is_coming(page, -1);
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
            let (mesh, pinned, parts, bytes) = (entry.mesh, entry.pinned, entry.parts, entry.bytes);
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
            let Some(at) = self.put(page, parts) else {
                without_slot += 1;
                if without_slot > self.cooling.len() {
                    self.make_place(parts, frame, pinned, &mut change);
                }
                self.arrived.push((page, block));
                continue;
            };
            self.reads -= 1;
            self.is_coming(page, -1);
            self.resident += 1;
            self.came += 1;
            filled += 1;
            if let Some(entry) = self.page_mut(page) {
                entry.state = State::Resident { at };
                entry.stamp = entry.stamp.max(frame);
            }
            self.list(page);
            change(Change::Fill { mesh, page, at, bytes, block });
        }
        self.spare = waiting;
    }

    /// The page that was out of use for longest, and the frame in which it was last seen.
    fn oldest(&mut self, frame: u32, forced: bool) -> Option<(u32, u32)> {
        (0..KINDS).filter_map(|kind| self.oldest_of(kind, frame, forced)).min()
    }

    /// The same among the pages of one kind.
    fn oldest_of(&mut self, kind: usize, frame: u32, forced: bool) -> Option<(u32, u32)> {
        while let Some(Reverse((seen, page))) = self.leaves[kind].peek().copied() {
            // All others were seen in that frame or later.
            if !forced && seen.saturating_add(KEEP_FRAMES) >= frame {
                return None;
            }
            let entry = self.page(page).filter(|p| matches!(p.state, State::Resident { .. }) && kind_of(p.parts) == kind);
            match entry.filter(|p| p.dependants == 0 && !p.pinned).map(|p| p.stamp) {
                Some(stamp) if stamp == seen => return Some((seen, page)),
                Some(stamp) => {
                    if let Some(mut first) = self.leaves[kind].peek_mut() {
                        *first = Reverse((stamp, page));
                    }
                }
                None => {
                    self.leaves[kind].pop();
                    if let Some(entry) = self.page_mut(page) {
                        entry.listed = false;
                    }
                }
            }
        }
        None
    }

    fn evict(&mut self, page: u32, frame: u32) {
        let State::Resident { at } = self.state(page) else { return };
        self.count_dependant(page, -1);
        self.vacate(at, frame);
        if let Some(entry) = self.page_mut(page) {
            entry.state = State::Absent;
            entry.thrown_out = Some(frame);
        }
    }
}

/// Entry `at` of the list of parents that `page` belongs to.
fn entry_parent(pages: &[Option<Page>], page: u32, at: u32) -> u32 {
    pages[page as usize].as_ref().map_or(page, |p| p.parents[at as usize])
}

#[cfg(test)]
mod tests {
    use horizon_nanite::gpu::{NONE, PAGE_BYTES};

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
                HMeshPage {
                    first_parent,
                    parent_count: parents.len() as u32,
                    bytes: PAGE_BYTES as u32,
                    ..bytemuck::Zeroable::zeroed()
                }
            })
            .collect();
        (pages, list)
    }

    /// What the shader sees: a table of places, and what is in each eighth of a slot. A change that the GPU could not
    /// follow, or a state it could draw a hole with, fails here.
    struct Gpu {
        table: Vec<u32>,
        heap: Vec<u32>,
        cleared: Vec<u32>,
        parents: Vec<Vec<u32>>,
        /// Eighths each page takes.
        sizes: Vec<u32>,
    }

    impl Gpu {
        fn apply(&mut self, frame: u32, change: Change<u32>) {
            match change {
                Change::Clear { page } => {
                    let at = std::mem::replace(&mut self.table[page as usize], NONE);
                    assert_ne!(at, NONE, "page {page} was resident");
                    for at in self.span(page, at) {
                        assert_eq!(std::mem::replace(&mut self.heap[at], NONE), page);
                        self.cleared[at] = frame;
                    }
                }
                Change::Fill { page, at, bytes, block, .. } => {
                    assert_eq!(block, page, "the block holds this page");
                    assert!(bytes <= self.sizes[page as usize] * (PAGE_BYTES as u32 / EIGHTHS));
                    for at in self.span(page, at) {
                        assert_eq!(self.heap[at], NONE, "eighth {at} still belongs to somebody");
                        assert!(self.cleared[at] == 0 || self.cleared[at] < frame, "a frame passes before a place is used again");
                        self.heap[at] = page;
                    }
                    self.table[page as usize] = at;
                }
                Change::Drop { .. } => {}
            }
        }
        /// The eighths of a page. It lies in one slot.
        fn span(&self, page: u32, at: u32) -> std::ops::Range<usize> {
            let size = self.sizes[page as usize];
            assert!(at % size == 0 && at % EIGHTHS + size <= EIGHTHS, "page {page} of {size} eighths at {at}");
            at as usize..(at + size) as usize
        }
        fn slots_used(&self) -> usize {
            self.heap.chunks(EIGHTHS as usize).filter(|slot| slot.iter().any(|page| *page != NONE)).count()
        }
        fn check(&self) {
            for (page, at) in self.table.iter().enumerate().filter(|(_, at)| **at != NONE) {
                assert!(self.span(page as u32, *at).all(|at| self.heap[at] == page as u32));
                for parent in &self.parents[page] {
                    assert_ne!(self.table[*parent as usize], NONE, "page {page} is there without page {parent}");
                }
            }
        }
    }

    /// What [`Residency::oldest_of`] has to find, by looking at every page.
    fn oldest_of_all(residency: &Residency<u32>, kind: usize, frame: u32, forced: bool) -> Option<(u32, u32)> {
        let pages = residency.slots.iter().flat_map(Slot::pages).filter(|page| residency.can_go(*page, frame, forced));
        let entries = pages.map(|page| (residency.page(page).unwrap(), page)).filter(|(entry, _)| kind_of(entry.parts) == kind);
        entries.map(|(entry, page)| (entry.stamp, page)).min()
    }

    #[test]
    fn residency_is_closed_upwards() {
        let mut random = Random(0x1234_5678_9abc_def1);
        let (mut fills, mut clears, mut faults, mut moves) = (0, 0, 0, 0);
        for order in 0..10_000u32 {
            // Two meshes of up to 20 pages with any parents that come before them.
            let mut gpu = Gpu { table: vec![], heap: vec![], cleared: vec![], parents: vec![], sizes: vec![] };
            let mut slots = 3 + random.below(12);
            let mut residency = Residency::new(slots);
            residency.shares = order % 2 == 1;
            let eighths = |slots: u32| (slots * EIGHTHS) as usize;
            (gpu.heap, gpu.cleared) = (vec![NONE; eighths(slots)], vec![0; eighths(slots)]);
            for mesh in 0..2 {
                let base = gpu.table.len() as u32;
                let parents: Vec<Vec<u32>> = (0..1 + random.below(20))
                    .map(|page| (0..page.min(random.below(4))).map(|_| random.below(page)).collect())
                    .collect();
                let (mut pages, list) = records(&parents.iter().map(Vec::as_slice).collect::<Vec<_>>());
                for page in &mut pages {
                    let size = if residency.shares { 1 << random.below(4) } else { EIGHTHS };
                    gpu.sizes.push(size);
                    // Any size that needs so many eighths.
                    page.bytes = size * (PAGE_BYTES as u32 / EIGHTHS) - random.below(size * 2_000) * 4;
                }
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
                    let is_empty = |slot: u32| gpu.heap[eighths(slot)..eighths(slot + 1)].iter().all(|page| *page == NONE);
                    assert!(slot.is_none_or(|slot| is_empty(slot) && !claimed.contains(&slot)));
                    claimed.extend(slot);
                } else if random.below(8) == 0
                    && let Some(slot) = claimed.pop()
                {
                    residency.release(slot, frame);
                    gpu.cleared[eighths(slot)..eighths(slot + 1)].fill(frame);
                }
                residency.upload(frame, 1 + random.below(4) as usize, |change| {
                    match change {
                        Change::Fill { at, .. } => {
                            assert!(!claimed.contains(&(at / EIGHTHS)), "eighth {at} belongs to somebody else");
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
                    if let Some(shrunk) = residency.shrink(wanted, frame, |change| gpu.apply(frame, change)) {
                        let left = shrunk.slots;
                        assert!(left >= wanted && left < slots && claimed.iter().all(|slot| *slot < left));
                        for [old, new] in shrunk.moved {
                            assert!(old >= left && new < left && !claimed.contains(&new));
                            assert!(gpu.heap[eighths(new)..eighths(new + 1)].iter().all(|page| *page == NONE));
                            gpu.heap.copy_within(eighths(old)..eighths(old + 1), eighths(new));
                            moves += 1;
                        }
                        for [page, at] in shrunk.pages {
                            assert!(std::mem::replace(&mut gpu.table[page as usize], at) as usize >= eighths(left));
                        }
                        slots = left;
                        gpu.heap.truncate(eighths(slots));
                        // It is another heap, which no earlier frame draws from.
                        gpu.cleared = vec![0; eighths(slots)];
                    }
                    gpu.check();
                } else if random.below(20) == 0 {
                    slots += 1 + random.below(4);
                    residency.grow(slots);
                    gpu.heap.resize(eighths(slots), NONE);
                    gpu.cleared.resize(eighths(slots), 0);
                }
                for (kind, forced) in (0..KINDS).flat_map(|kind| [(kind, false), (kind, true)]) {
                    let expected = oldest_of_all(&residency, kind, frame, forced);
                    assert_eq!(residency.oldest_of(kind, frame, forced), expected, "kind {kind}, forced {forced}, frame {frame}");
                }
                assert_eq!(residency.resident_pages() as usize, gpu.table.iter().filter(|s| **s != NONE).count());
                assert_eq!(residency.used_slots(), gpu.slots_used() + claimed.len());
                let cooling = |slot: &&Slot| matches!(slot, Slot::Split { held, .. } if held.contains(&COOLING)) && slot.pages().next().is_none();
                let cooling = residency.slots.iter().filter(cooling).count();
                assert_eq!(residency.free.len() + cooling + residency.used_slots(), slots as usize, "no slot is lost");
                // Every place is free, on offer, cooling or in use.
                let offered: usize = residency.open.iter().zip([8, 4, 2, 1]).map(|(open, size)| open.len() * size).sum();
                let held = gpu.heap.iter().filter(|page| **page != NONE).count();
                let mut cools = 0;
                for (at, _) in &residency.cooling {
                    let Slot::Split { parts, .. } = residency.slots[(at / EIGHTHS) as usize] else { panic!("{at} is cooling") };
                    cools += (EIGHTHS / parts) as usize;
                }
                assert_eq!(offered + held + cools + (residency.free.len() + claimed.len()) * 8, eighths(slots));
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
                assert_eq!(residency.coming, [0; KINDS]);
            }
        }
        println!("{fills} fills, {clears} clears, {faults} faults, {moves} moves");
        assert!(fills > 50_000 && clears > 5_000 && faults > 5_000 && moves > 1_000, "{fills} {clears} {faults} {moves}");
    }

    fn slots(slots: usize) -> Room {
        Room { slots, ..Default::default() }
    }

    /// A page that fills its slot.
    fn fill(page: u32, slot: u32) -> Change<u32> {
        Change::Fill { mesh: 0, page, at: slot * EIGHTHS, bytes: PAGE_BYTES as u32, block: page }
    }

    fn load(residency: &mut Residency<u32>, page: u32, frame: u32) {
        let mut reads = vec![];
        residency.request(page, frame, &mut slots(MAX_READS), |read| reads.push(read));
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
    fn more_is_read_at_once_behind_a_cover() {
        const PAGES: usize = 300;
        let (pages, parents) = records(&[&[] as &[u32]; PAGES]);
        let mut residency = Residency::<u32>::new(PAGES as u32);
        residency.register(0, 0, &pages, &parents, &[]);
        let read = |residency: &mut Residency<u32>| {
            let mut reads = 0;
            for page in 0..PAGES as u32 {
                residency.request(page, 1, &mut slots(PAGES), |_| reads += 1);
            }
            reads
        };
        assert_eq!(read(&mut residency), MAX_READS);
        residency.most_reads = MAX_READS_COVERED;
        assert_eq!(read(&mut residency), MAX_READS_COVERED - MAX_READS);
        residency.most_reads = MAX_READS;
        assert_eq!(read(&mut residency), 0, "what is on its way is waited for");
    }

    #[test]
    fn slot_reuse_waits_a_frame() {
        let (pages, parents) = records(&[&[], &[0], &[0]]);
        let mut residency = Residency::new(2);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 1, 1);
        assert_eq!(
            upload(&mut residency, 1),
            [fill(0, 0), fill(1, 1)]
        );
        load(&mut residency, 2, 20);
        // Page 0 is needed by both, so page 1 goes, though nobody used page 0 since either.
        assert_eq!(upload(&mut residency, 20), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 20), [], "the frame that cleared it can still draw from the slot");
        assert_eq!(upload(&mut residency, 21), [fill(2, 1)]);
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
        assert_eq!(residency.room(31), slots(0));
        load(&mut residency, 2, 31);
        assert_eq!(upload(&mut residency, 31), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 32), [Change::Fill { mesh: 1, page: 2, at: EIGHTHS, bytes: PAGE_BYTES as u32, block: 2 }]);
        // Now both slots hold a coarsest level, and nothing can push those out.
        load(&mut residency, 3, 500);
        assert_eq!(upload(&mut residency, 500), []);
        assert_eq!(upload(&mut residency, 900), [Change::Drop { block: 3 }]);
    }

    /// Two pages that are used by turns have one slot. Each finds it free, because the other one hasn't been used for some frames.
    #[test]
    fn pages_that_throw_each_other_out_by_turns_are_counted() {
        let (pages, parents) = records(&[&[], &[0], &[0]]);
        let mut residency = Residency::new(2);
        residency.register(0, 0, &pages, &parents, &[0]);
        let mut found = vec![];
        for turn in 1..=4 {
            let frame = turn * 16;
            assert!(turn == 1 || residency.room(frame).slots > 0);
            load(&mut residency, 1 + turn % 2, frame);
            found.push(residency.again());
            (frame..frame + 4).for_each(|frame| drop(upload(&mut residency, frame)));
            assert!(residency.is_resident(1 + turn % 2));
        }
        assert_eq!(found, [0, 0, 1, 1]);
        // After a long time it is only something else that is looked at.
        load(&mut residency, 2, 64 + AGAIN_FRAMES + 60);
        assert_eq!(residency.again(), 0);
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
        assert_eq!((residency.needed(31, 0), residency.room(31)), (2, slots(0)));

        // The rest gets along with the other slot.
        load(&mut residency, 2, 60);
        assert_eq!(upload(&mut residency, 60), [Change::Clear { page: 1 }]);
        assert_eq!(upload(&mut residency, 61), [fill(2, 1)]);
        residency.release(0, 61);
        load(&mut residency, 1, 61);
        assert_eq!(upload(&mut residency, 61), [], "the frame that released it can still draw from it");
        assert_eq!(upload(&mut residency, 62), [fill(1, 0)]);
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
        assert_eq!(residency.room(5), slots(1), "all of them were used a moment ago, and one slot is free");
        assert_eq!(residency.room(20), slots(5));
        // 3 is in use, so what it depends on stays too.
        residency.stamp(3, 20);
        assert_eq!(residency.room(20), slots(2));
        // 2 is in use and 3 isn't.
        let mut residency = Residency::new(5);
        residency.register(0, 0, &pages, &parents, &[0]);
        load(&mut residency, 3, 1);
        load(&mut residency, 4, 1);
        upload(&mut residency, 1);
        residency.stamp(2, 20);
        assert_eq!(residency.room(20), slots(2));
    }

    #[test]
    fn small_pages_share_a_slot_and_a_large_one_gets_it_when_all_of_them_go() {
        let (mut pages, parents) = records(&[&[] as &[u32]; 12]);
        // Nine quarters, one page just too large for a half, an eighth and a whole one.
        for (page, eighths) in pages.iter_mut().zip([2, 2, 2, 2, 2, 2, 2, 2, 2, 5, 1, 8]) {
            page.bytes = eighths * PAGE_BYTES as u32 / EIGHTHS;
        }
        let mut residency = Residency::new(3);
        residency.shares = true;
        residency.register(0, 0, &pages, &parents, &[]);
        (0..8).for_each(|page| load(&mut residency, page, 1));
        let places: Vec<u32> = upload(&mut residency, 1).iter().map(|c| if let Change::Fill { at, .. } = c { *at } else { NONE }).collect();
        assert_eq!(places, [0, 2, 4, 6, 8, 10, 12, 14]);
        assert_eq!((residency.used_slots(), residency.needed(1, 0), residency.room(1)), (2, 2, slots(1)));
        load(&mut residency, 9, 1);
        assert_eq!(upload(&mut residency, 1), [Change::Fill { mesh: 0, page: 9, at: 16, bytes: pages[9].bytes, block: 9 }]);

        // Another quarter takes the place of the oldest one, and not of the page that isn't its size.
        (0..8).filter(|page| *page != 5).for_each(|page| residency.stamp(page, 10));
        load(&mut residency, 8, 30);
        assert_eq!(upload(&mut residency, 30), [Change::Clear { page: 5 }]);
        assert_eq!(upload(&mut residency, 31), [Change::Fill { mesh: 0, page: 8, at: 10, bytes: pages[8].bytes, block: 8 }]);

        // A whole page takes the slot of four that nobody uses rather than the one with a page in use.
        [9, 4].iter().for_each(|page| residency.stamp(*page, 60));
        load(&mut residency, 11, 60);
        assert_eq!(upload(&mut residency, 60), [0, 1, 2, 3].map(|page| Change::Clear { page }));
        assert_eq!(upload(&mut residency, 61), [fill(11, 0)]);
        // Page 4 was seen a moment ago, and the three beside it could go for other quarters only.
        let room = residency.room(62);
        assert_eq!((room.slots, room.parts), (0, [0, 0, 3, 0]));
        let room = residency.room(80);
        assert_eq!(room.slots, 3);
        residency.stamp(6, 80);
        let mut room = residency.room(80);
        assert_eq!((room.slots, room.parts), (2, [0, 0, 3, 0]));
        assert!(room.take(8) && room.parts == [0, 0, 3, 7] && room.take(1) && !room.take(1) && room.take(4));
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
            residency.request(1, frame, &mut slots(1), |read| asked = Some(read));
            asked.map(|read| residency.finish(read.page, read.ticket, 1, Some(fault), frame).1)
        };
        assert_eq!(ask(10, Fault::Unreadable), Some(true));
        assert_eq!(ask(11, Fault::Unreadable), None);
        assert_eq!(ask(100, Fault::Unreadable), Some(false), "one message is enough");
        assert_eq!(ask(1_000, Fault::Damaged), Some(false));
        assert_eq!(ask(100_000, Fault::Damaged), None);
    }
}

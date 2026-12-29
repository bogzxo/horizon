//! Memory for meshoptimizer that stays with a thread for the time of a job.
//!
//! meshoptimizer asks for about twenty blocks in each call and gives them back at its end. Many of them are larger than
//! 16 KB, and for those Windows' heap has one lock for all threads, so twelve of them mostly waited for each other. It gives
//! back in the opposite order, which the comment of `meshopt_setAllocator` in `meshoptimizer.h` promises, so one piece of
//! memory with a mark for how much of it is in use is all that a call needs.
//!
//! The only module of this crate with `unsafe`. A job owns its [`Block`], and [`lend`] gives it to the thread for one call.
//! Nothing stays behind in a thread that has no job, so a cook leaves no memory in use.
#![allow(unsafe_code)]
#![cfg(not(target_arch = "wasm32"))]

use std::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Once;

/// Every block starts at a multiple of this, and so many bytes before it belong to its [`Head`].
const ALIGN: usize = 64;
/// A block for a call that needs more isn't kept.
const MOST: usize = 4 << 20;

/// Memory of a job that meshoptimizer uses again and again. Empty at first, and then as large as the calls need it.
#[derive(Default)]
pub(crate) struct Block {
    memory: Option<NonNull<u8>>,
    size: usize,
    /// The most that a call would have needed so far, without those that need more than is kept.
    needed: usize,
}

// SAFETY: a `Block` is the only owner of its memory, as a `Box<[u8]>` would be. The thread it is lent to has a copy of the
// pointer, but only within `lend`, which borrows the `Block` for as long.
unsafe impl Send for Block {}

impl Block {
    /// The memory of a block of `size` bytes, or of one with its head.
    fn layout(size: usize) -> Layout {
        match Layout::from_size_align(size, ALIGN) {
            Ok(layout) => layout,
            // More than there can be. meshoptimizer asks for that when a multiplication would overflow.
            Err(_) => std::process::abort(),
        }
    }

    fn grow(&mut self) {
        if self.needed <= self.size {
            return;
        }
        *self = Self { needed: self.needed, ..Self::default() };
        let size = self.needed.next_power_of_two();
        self.memory = Some(get(Self::layout(size)));
        self.size = size;
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if let Some(memory) = self.memory {
            // SAFETY: `grow` got it with this layout, and it is given back only here. Nobody else has the pointer, because
            // `lend` borrows the `Block`.
            unsafe { dealloc(memory.as_ptr(), Self::layout(self.size)) }
        }
    }
}

fn get(layout: Layout) -> NonNull<u8> {
    // SAFETY: no layout here has a size of zero: `grow` comes with a power of two and `take` with a head at least.
    NonNull::new(unsafe { alloc(layout) }).unwrap_or_else(|| handle_alloc_error(layout))
}

/// What a thread was lent.
#[derive(Clone, Copy)]
struct Lent {
    memory: *mut u8,
    size: usize,
    used: usize,
    needed: usize,
}

const NOTHING: Lent = Lent { memory: null_mut(), size: 0, used: 0, needed: 0 };

thread_local! {
    static LENT: Cell<Lent> = const { Cell::new(NOTHING) };
}

/// What stands before each block that meshoptimizer gets.
#[derive(Clone, Copy)]
struct Head {
    /// How much of the lent memory was in use before it.
    before: usize,
    /// The size with the head of one that is on its own, or 0 for a part of the lent memory.
    alone: usize,
}

/// Calls something that calls meshoptimizer, which gets its memory from `block`. What doesn't fit comes from the heap as
/// always, and the next time `block` is large enough.
pub(crate) fn lend<R>(block: &mut Block, call: impl FnOnce() -> R) -> R {
    /// Takes it back, also from a call that panics.
    struct Back<'a>(&'a mut Block, Lent);
    impl Drop for Back<'_> {
        fn drop(&mut self) {
            let lent = LENT.replace(self.1);
            if lent.needed <= MOST {
                self.0.needed = self.0.needed.max(lent.needed);
            }
        }
    }
    ready();
    block.grow();
    let memory = block.memory.map_or(null_mut(), NonNull::as_ptr);
    let lent = Lent { memory, size: block.size, ..NOTHING };
    let _back = Back(block, LENT.replace(lent));
    call()
}

/// Tells meshoptimizer where to get its memory. Has to come before every call that isn't within [`lend`], because
/// meshoptimizer must not be at work in another thread meanwhile. All calls are in this crate.
pub(crate) fn ready() {
    static READY: Once = Once::new();
    // SAFETY: nobody else is within meshoptimizer now, as every call of it in this crate comes after a call of `ready`, the
    // first of those is this one, and the others wait for its end. No other crate of the engine uses it. The two functions
    // do what `operator new` and `operator delete` do, for any size and from any thread.
    READY.call_once(|| unsafe { meshopt::ffi::meshopt_setAllocator(Some(take), Some(give)) });
}

/// `size` bytes for meshoptimizer.
unsafe extern "C" fn take(size: usize) -> *mut c_void {
    let mut lent = LENT.get();
    let Some(whole) = size.checked_next_multiple_of(ALIGN).and_then(|size| size.checked_add(ALIGN)) else {
        std::process::abort()
    };
    let before = lent.used;
    // As if everything had fit, so that it does the next time.
    lent.used += whole;
    lent.needed = lent.needed.max(lent.used);
    LENT.set(lent);
    let (start, alone) = if lent.used <= lent.size {
        // SAFETY: `before + whole` is no more than the size of the lent memory.
        (unsafe { lent.memory.add(before) }, 0)
    } else {
        (get(Block::layout(whole)).as_ptr(), whole)
    };
    // SAFETY: `start` has room for `whole` bytes that nobody uses, `ALIGN` of them for the head, which is smaller, and is a
    // multiple of `ALIGN`: `memory` and what `get` returns are by their layout, and `before` is a sum of such sizes.
    unsafe {
        start.cast::<Head>().write(Head { before, alone });
        start.add(ALIGN).cast()
    }
}

/// Takes back what [`take`] gave. meshoptimizer gives back the last one first and in the same thread.
unsafe extern "C" fn give(block: *mut c_void) {
    // SAFETY: `block` is from `take`, so its head lies `ALIGN` bytes before it, and nobody wrote there since.
    let (start, Head { before, alone }) = unsafe {
        let start = block.cast::<u8>().sub(ALIGN);
        (start, start.cast::<Head>().read())
    };
    LENT.set(Lent { used: before, ..LENT.get() });
    if alone > 0 {
        // SAFETY: `take` got it with this layout, and meshoptimizer gives each block back once.
        unsafe { dealloc(start, Block::layout(alone)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes blocks as meshoptimizer does, fills each to its end, and looks whether all of them are still whole.
    fn call(sizes: &[usize]) -> usize {
        let blocks: Vec<(*mut u8, usize)> = sizes
            .iter()
            // SAFETY: any size is allowed.
            .map(|size| (unsafe { take(*size) }.cast(), *size))
            .collect();
        for (number, (block, size)) in blocks.iter().enumerate() {
            assert_eq!(*block as usize % ALIGN, 0);
            // SAFETY: a block of `size` bytes.
            unsafe { block.write_bytes(number as u8 + 1, *size) }
        }
        for (number, (block, size)) in blocks.iter().enumerate() {
            // SAFETY: as above, and now it has been written to.
            let bytes = unsafe { std::slice::from_raw_parts(*block, *size) };
            assert!(bytes.iter().all(|b| *b == number as u8 + 1), "block {number} of {sizes:?}");
        }
        let alone = blocks.iter().filter(|(block, _)| {
            // SAFETY: the head is there until the block is given back.
            unsafe { block.sub(ALIGN).cast::<Head>().read() }.alone > 0
        });
        let alone = alone.count();
        // SAFETY: each once, the last one first.
        blocks.iter().rev().for_each(|(block, _)| unsafe { give(block.cast()) });
        alone
    }

    /// The crate denies it, and here is all that allows it.
    #[test]
    fn nothing_else_in_the_crate_is_unsafe() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut allowed, mut folders) = (vec![], vec![source.clone()]);
        while let Some(folder) = folders.pop() {
            for file in std::fs::read_dir(folder).unwrap() {
                let file = file.unwrap().path();
                if file.is_dir() {
                    folders.push(file);
                    continue;
                }
                let text = std::fs::read_to_string(&file).unwrap();
                if text.lines().any(|line| line.trim_start().starts_with("#") && line.contains("allow(unsafe_code)")) {
                    allowed.push(file.strip_prefix(&source).unwrap().to_owned());
                }
            }
        }
        assert_eq!(allowed, [std::path::Path::new("stack.rs")]);
    }

    #[test]
    fn a_block_is_used_again() {
        let mut block = Block::default();
        let sizes = [100, 0, 64, 40_000, 1];
        // The first call has none yet, and the second finds all it needs.
        assert_eq!(lend(&mut block, || call(&sizes)), sizes.len());
        assert_eq!(lend(&mut block, || (call(&sizes), call(&sizes), call(&[7]))), (0, 0, 0));
        let size = block.size;
        // More than before: what still fits comes from the block.
        assert_eq!(lend(&mut block, || call(&[1_000, size, 10])), 2);
        assert_eq!(lend(&mut block, || call(&[1_000, size, 10])), 0);
        assert!(block.size > size);
        // So much isn't kept, and changes nothing for the others.
        assert_eq!(lend(&mut block, || call(&[MOST])), 1);
        assert_eq!(lend(&mut block, || call(&[MOST])), 1);
        assert!(block.size < MOST);
        assert_eq!(lend(&mut block, || call(&[1_000, size, 10])), 0);
        // Without one everything comes from the heap, and nothing is left behind.
        assert_eq!(call(&sizes), sizes.len());
        let lent = LENT.get();
        assert_eq!((lent.memory, lent.used), (null_mut(), 0));
    }

    #[test]
    fn a_call_that_panics_gives_the_block_back() {
        let mut block = Block::default();
        lend(&mut block, || call(&[1_000]));
        let panicked =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lend(&mut block, || panic!("on purpose"))));
        assert!(panicked.is_err());
        assert!(LENT.get().memory.is_null());
        assert_eq!(lend(&mut block, || call(&[1_000])), 0);
    }
}

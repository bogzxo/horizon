//! Letting go of values nested deeper than the stack can follow.
//!
//! Dropping a list drops what is in it, and so on down, one stack frame a level. A script can nest a million levels
//! (`while i < 1000000 { x = [x] }`) and be inside the loop limit, then the drop at the end would run off a small
//! stack (WebAssembly's, a worker thread's) and take the process with it. A container that finds itself deeper than
//! [`DIRECT_DEPTH`] levels into a drop hands what it holds to a queue instead, and the outermost drop empties the
//! queue in a loop, so the stack never gets deeper than that however deep the value is.

use std::cell::{Cell, RefCell};

use crate::value::{Env, V};

/// How many levels of containers are dropped by recursion before the rest is queued.
const DIRECT_DEPTH: usize = 24;

/// What waits to be dropped, held for nothing but that.
#[allow(dead_code)]
enum Pending {
    Value(V),
    Scope(Env),
}

thread_local! {
    static DEPTH: Cell<usize> = const { Cell::new(0) };
    static DRAINING: Cell<bool> = const { Cell::new(false) };
    static QUEUE: RefCell<Vec<Pending>> = const { RefCell::new(Vec::new()) };
}

/// Whether dropping this holds on to anything that drops deeper in turn.
fn nests(v: &V) -> bool {
    matches!(
        v,
        V::List(_) | V::Obj(_) | V::Func(_) | V::Builtin(_) | V::Native(_)
    )
}

/// Drops `held` (what a container held), one level further in.
pub(crate) fn release_values(held: Vec<V>) {
    if !held.iter().any(nests) {
        return;
    }
    release(held.into_iter().map(Pending::Value).collect());
}

/// Drops what a scope held: its variables' values and the scope it grew out of.
pub(crate) fn release_scope(values: Vec<V>, parent: Option<Env>) {
    if !values.iter().any(nests) && parent.is_none() {
        return;
    }
    let mut held: Vec<Pending> = values.into_iter().map(Pending::Value).collect();
    held.extend(parent.map(Pending::Scope));
    release(held);
}

fn release(held: Vec<Pending>) {
    let depth = DEPTH.try_with(Cell::get).unwrap_or(0);
    if depth >= DIRECT_DEPTH {
        // Too deep to recurse, left for the outermost drop to get to
        let queued = QUEUE.try_with(|queue| queue.borrow_mut().extend(held));
        // Gone with the thread, nothing to queue on, and nothing left to be deep either
        let _ = queued;
        return;
    }
    let _ = DEPTH.try_with(|d| d.set(depth + 1));
    drop(held);
    let _ = DEPTH.try_with(|d| d.set(depth));
    if depth == 0 {
        drain();
    }
}

fn drain() {
    if DRAINING.try_with(|d| d.replace(true)).unwrap_or(true) {
        return;
    }
    loop {
        let next = QUEUE
            .try_with(|queue| queue.borrow_mut().pop())
            .ok()
            .flatten();
        let Some(next) = next else { break };
        let _ = DEPTH.try_with(|d| d.set(1));
        drop(next);
        let _ = DEPTH.try_with(|d| d.set(0));
    }
    let _ = DRAINING.try_with(|d| d.set(false));
}

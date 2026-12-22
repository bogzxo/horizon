//! Keeping recursion inside the stack there is.
//!
//! Recursion in the parser and the evaluator follows what a script writes, so a script can write itself past the end
//! of a stack (`((((...` a few thousand deep, a function calling itself) and take the whole process with it, which
//! no error can catch. Both measure how much stack they have used, from the address of a local variable (the stack
//! grows down on every target this builds for, WebAssembly's shadow stack included), and stop with an error at a
//! budget instead.

/// What a run may use of the stack, unless the host says otherwise: well inside the 1 MiB of a Windows main thread
/// and of WebAssembly's stack.
pub const DEFAULT_STACK_BUDGET: usize = 384 * 1024;

/// A place on the stack, where something starts measuring from.
#[inline(never)]
pub(crate) fn mark() -> usize {
    let here = 0u8;
    std::hint::black_box(&here) as *const u8 as usize
}

/// How far down the stack is from `base`.
#[inline(never)]
pub(crate) fn used(base: usize) -> usize {
    base.saturating_sub(mark())
}

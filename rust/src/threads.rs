//! A few threads for work that one frame waits for and that is too much for one of them, such as the poses of many figures or the plants
//! below a brush.

/// Half of the threads that the computer has and no more than four, so that sound and loading keep theirs. The thread that asks waits
/// meanwhile. `None` where there is only one.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    let start = || {
        let threads = std::thread::available_parallelism().map_or(1, |cores| cores.get() / 2).min(4);
        let builder = rayon::ThreadPoolBuilder::new().num_threads(threads).thread_name(|at| format!("Frame {at}"));
        (threads > 1).then(|| builder.build().ok()).flatten()
    };
    POOL.get_or_init(start).as_ref()
}

/// Does something with each of `items`, several at a time if `is_much`. To wake the threads takes longer than a little work.
pub(crate) fn on_each<T: Send>(items: &mut [T], is_much: bool, work: impl Fn(&mut T) + Sync) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(pool) = pool().filter(|_| is_much && items.len() > 1) {
        use rayon::prelude::*;
        let work = &work;
        return pool.install(|| items.par_iter_mut().for_each(work));
    }
    _ = is_much;
    items.iter_mut().for_each(work);
}

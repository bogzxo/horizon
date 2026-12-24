//! Pipelines that are compiled beside the page in a browser, which has no threads.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(module = "/src/rehearsal.js")]
extern "C" {
    type Coming;
    #[wasm_bindgen(method, getter)]
    fn over(this: &Coming) -> bool;
    #[wasm_bindgen(js_name = beginRehearsal)]
    fn begin_rehearsal();
    #[wasm_bindgen(js_name = endRehearsal)]
    fn end_rehearsal() -> Coming;
}

/// The pipelines of something that was made to no effect, so that the browser has them when it is made in earnest.
/// Keep this until then. How it goes is in `rehearsal.js`.
pub struct Rehearsal(Coming);

impl Rehearsal {
    /// What `make` makes can't be used and is dropped. It must not begin another rehearsal.
    pub fn of<T>(make: impl FnOnce() -> T) -> Self {
        begin_rehearsal();
        drop(make());
        Self(end_rehearsal())
    }

    /// Whether every pipeline has come.
    pub fn is_over(&self) -> bool {
        self.0.over()
    }
}

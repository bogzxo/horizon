//! Asset delivery for platforms that cannot read files synchronously.
//!
//! [`FetchSource`] fills a [`PrimedSource`] with files. In a browser (`wasm32`) each file is an
//! HTTP `fetch` of a path relative to the page, through `web-sys`. On every other target the
//! same calls read from a directory, so game code that primes its assets before it loads them
//! runs unchanged natively. Nothing here opens a socket itself: in the browser the page's own
//! fetch does, and a `base` that is a relative path keeps it on the page's origin.
//!
//! The flow is "prime, then read":
//!
//! 1. Install `fetch.source()` in the [`crate::ContentStore`].
//! 2. Start the fetches with [`FetchSource::spawn_fetch`] (or `await` [`FetchSource::fetch_all`]).
//! 3. Watch [`crate::ContentStore::load_state`] (or [`PrimedSource::pending`]) until the files
//!    are `Loaded` or `Failed`, then read them like any other content.

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Arc, Weak};

use crate::error::ContentError;
use crate::paths::{is_rooted, normalize_relative};
use crate::primed::{Primed, PrimedSource};
use crate::source::{ContentStore, ReadAll};

/// Called with the path of a file whose bytes changed after they were first stored.
pub type ReplacedHook = Arc<dyn Fn(&str) + Send + Sync>;

/// Bounds on what one source will fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchLimits {
    /// The largest single file (64 MiB). Larger responses fail instead of filling memory.
    pub max_file_bytes: usize,
    /// How many requests are in flight at once in a browser (6).
    pub concurrency: usize,
    /// The most paths a manifest may list (10 000).
    pub max_manifest_entries: usize,
}

impl Default for FetchLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 64 * 1024 * 1024,
            concurrency: 6,
            max_manifest_entries: 10_000,
        }
    }
}

/// What a batch of fetches did.
#[derive(Debug, Default)]
pub struct FetchReport {
    /// Files now readable that were not, or whose bytes changed.
    pub stored: usize,
    /// Files fetched again with the same bytes.
    pub unchanged: usize,
    /// Files that did not arrive, with why. Each is also `Failed` in the source.
    pub failed: Vec<(String, ContentError)>,
}

impl FetchReport {
    pub fn is_ok(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Fetches files into a [`PrimedSource`]. Clones share the source and the limits.
#[derive(Clone)]
pub struct FetchSource {
    primed: PrimedSource,
    base: Arc<str>,
    limits: FetchLimits,
    replaced: Option<ReplacedHook>,
}

impl std::fmt::Debug for FetchSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FetchSource")
            .field("base", &self.base)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl FetchSource {
    /// Fetches `path` from `base/path`. `base` is a URL prefix relative to the page in a
    /// browser (`"assets"`, or `""` for the page's own folder) and a directory natively.
    pub fn new(base: impl Into<String>) -> Self {
        Self::with_source(base, PrimedSource::new())
    }

    /// Like [`FetchSource::new`] filling a source that already exists (one with its own limit,
    /// or one with some files embedded).
    pub fn with_source(base: impl Into<String>, primed: PrimedSource) -> Self {
        Self {
            primed,
            base: Arc::from(base.into().as_str()),
            limits: FetchLimits::default(),
            replaced: None,
        }
    }

    pub fn with_limits(mut self, limits: FetchLimits) -> Self {
        self.limits = FetchLimits {
            concurrency: limits.concurrency.max(1),
            ..limits
        };
        self
    }

    /// Calls `hook` when a refetch brings different bytes for a file.
    pub fn on_replaced(mut self, hook: ReplacedHook) -> Self {
        self.replaced = Some(hook);
        self
    }

    /// Has a refetch with new bytes tell `store` the path was reloaded, so caches that listen
    /// (see [`crate::AssetCache::invalidate_on_reload`]) drop their copy. The store is held
    /// weakly: the store owns this source, not the other way round.
    pub fn notify_store(self, store: &Arc<ContentStore>) -> Self {
        let store: Weak<ContentStore> = Arc::downgrade(store);
        self.on_replaced(Arc::new(move |path| {
            if let Some(store) = store.upgrade() {
                store.notify_reloaded(path);
            }
        }))
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn limits(&self) -> FetchLimits {
        self.limits
    }

    /// The source the fetches fill. Install this in a [`ContentStore`].
    pub fn source(&self) -> PrimedSource {
        self.primed.clone()
    }

    /// Notes the fetch of `path` as started and returns the key it is kept under.
    fn begin(&self, path: &str) -> Result<String, ContentError> {
        if is_rooted(path) {
            return Err(ContentError::invalid_path(
                path,
                "A fetched path must be relative.",
            ));
        }
        let key = normalize_relative(path)?;
        if key.is_empty() {
            return Err(ContentError::invalid_path(path, "A fetched path is empty."));
        }
        self.primed.mark_pending(&key)?;
        Ok(key)
    }

    /// Notes every distinct path as pending. Paths that cannot be fetched are reported at once.
    fn begin_all(&self, paths: &[String]) -> (Vec<String>, Vec<(String, ContentError)>) {
        let mut seen = BTreeSet::new();
        let mut keys = Vec::new();
        let mut failed = Vec::new();
        for path in paths {
            match self.begin(path) {
                Ok(key) => {
                    if seen.insert(key.clone()) {
                        keys.push(key);
                    }
                }
                Err(error) => failed.push((path.clone(), error)),
            }
        }
        (keys, failed)
    }

    /// Fetches one file whose fetch was begun, and stores it or records why it failed.
    async fn run_begun(&self, key: &str) -> Result<Primed, ContentError> {
        match self.transport(key).await {
            Ok(bytes) => match self.primed.prime(key, bytes) {
                Ok(outcome) => {
                    if outcome == Primed::Replaced {
                        if let Some(hook) = &self.replaced {
                            hook(key);
                        }
                    }
                    Ok(outcome)
                }
                Err(error) => {
                    self.primed.mark_failed(key, error.to_string());
                    Err(error)
                }
            },
            Err(message) => {
                self.primed.mark_failed(key, message.clone());
                Err(ContentError::io(key, message))
            }
        }
    }

    /// Fetches one file. While it runs the source reports the path as pending.
    pub async fn fetch(&self, path: &str) -> Result<Primed, ContentError> {
        let key = self.begin(path)?;
        self.run_begun(&key).await
    }

    /// Fetches every path (each once), several at a time in a browser. Failures do not stop the
    /// rest: they come back in the report.
    pub async fn fetch_all(&self, paths: &[String]) -> FetchReport {
        let (keys, failed) = self.begin_all(paths);
        self.run_keys(keys, failed).await
    }

    async fn run_keys(
        &self,
        keys: Vec<String>,
        failed: Vec<(String, ContentError)>,
    ) -> FetchReport {
        let mut report = FetchReport {
            failed,
            ..FetchReport::default()
        };
        for window in keys.chunks(self.limits.concurrency.max(1)) {
            for (key, result) in self.run_window(window).await {
                match result {
                    Ok(Primed::Unchanged) => report.unchanged += 1,
                    Ok(_) => report.stored += 1,
                    Err(error) => report.failed.push((key, error)),
                }
            }
        }
        report
    }

    /// Fetches a text file listing paths (one per line, `#` starts a comment) and then every
    /// file it lists. A browser cannot list a folder, so a build step writes this file.
    pub async fn fetch_manifest(&self, manifest: &str) -> Result<FetchReport, ContentError> {
        self.fetch(manifest).await?;
        let text = self
            .primed
            .read_text(manifest)
            .map_err(|e| ContentError::from_io(manifest, &e))?;
        let paths: Vec<String> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(str::to_owned)
            .collect();
        if paths.len() > self.limits.max_manifest_entries {
            return Err(ContentError::InvalidData(format!(
                "manifest '{manifest}' lists {} files, more than the limit of {}",
                paths.len(),
                self.limits.max_manifest_entries
            )));
        }
        Ok(self.fetch_all(&paths).await)
    }

    /// Starts fetching `paths` without waiting and calls `done` with the report when every one
    /// has arrived or failed. The paths are pending from this call on, so a loading screen
    /// that checks [`ContentStore::load_state`] right after sees them. In a browser this
    /// returns at once; natively the files are read before it returns.
    pub fn spawn_fetch(&self, paths: Vec<String>, done: impl FnOnce(FetchReport) + 'static) {
        let (keys, failed) = self.begin_all(&paths);
        let this = self.clone();
        spawn(async move {
            let report = this.run_keys(keys, failed).await;
            done(report);
        });
    }

    /// Like [`FetchSource::spawn_fetch`] for a manifest. `done` gets the manifest's own error
    /// if it could not be read.
    pub fn spawn_manifest(
        &self,
        manifest: String,
        done: impl FnOnce(Result<FetchReport, ContentError>) + 'static,
    ) {
        let _ = self.begin(&manifest);
        let this = self.clone();
        spawn(async move {
            let result = this.fetch_manifest(&manifest).await;
            done(result);
        });
    }
}

#[cfg(target_arch = "wasm32")]
fn spawn(future: impl Future<Output = ()> + 'static) {
    wasm_bindgen_futures::spawn_local(future);
}

/// Natively a fetch never waits on anything but the disk, so one poll finishes it.
#[cfg(not(target_arch = "wasm32"))]
fn spawn(future: impl Future<Output = ()> + 'static) {
    use std::task::{Context, Waker};
    let mut future = Box::pin(future);
    let mut cx = Context::from_waker(Waker::noop());
    // A future that did not finish here would have nothing to wake it; it is dropped.
    let _ = future.as_mut().poll(&mut cx);
}

#[cfg(not(target_arch = "wasm32"))]
impl FetchSource {
    async fn transport(&self, key: &str) -> Result<Vec<u8>, String> {
        use std::io::Read;
        let full = std::path::Path::new(&*self.base).join(key);
        let file = std::fs::File::open(&full).map_err(|e| e.to_string())?;
        let limit = self.limits.max_file_bytes;
        let mut bytes = Vec::new();
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() > limit {
            return Err(format!("larger than the {limit} byte file limit"));
        }
        Ok(bytes)
    }

    async fn run_window(&self, keys: &[String]) -> Vec<(String, Result<Primed, ContentError>)> {
        let mut out = Vec::with_capacity(keys.len());
        for key in keys {
            out.push((key.clone(), self.run_begun(key).await));
        }
        out
    }
}

#[cfg(target_arch = "wasm32")]
impl FetchSource {
    fn url_of(&self, key: &str) -> String {
        let path: Vec<String> = key
            .split('/')
            .map(|segment| String::from(js_sys::encode_uri_component(segment)))
            .collect();
        let path = path.join("/");
        let base = self.base.trim_end_matches('/');
        if base.is_empty() {
            path
        } else {
            format!("{base}/{path}")
        }
    }

    async fn transport(&self, key: &str) -> Result<Vec<u8>, String> {
        web::fetch_bytes(&self.url_of(key), self.limits.max_file_bytes).await
    }

    /// One window of requests in flight together: each runs as a browser promise and the
    /// window ends when all have settled.
    async fn run_window(&self, keys: &[String]) -> Vec<(String, Result<Primed, ContentError>)> {
        use wasm_bindgen::JsValue;
        use wasm_bindgen_futures::{JsFuture, future_to_promise};

        let promises = js_sys::Array::new();
        for key in keys {
            let this = self.clone();
            let key = key.clone();
            promises.push(&future_to_promise(async move {
                Ok(match this.run_begun(&key).await {
                    Ok(Primed::Unchanged) => JsValue::from_f64(0.0),
                    Ok(_) => JsValue::from_f64(1.0),
                    Err(error) => JsValue::from_str(&error.to_string()),
                })
            }));
        }
        // The promises never reject, so a failure here would be the runtime's own.
        let settled = JsFuture::from(js_sys::Promise::all(&promises)).await;
        let results = settled.map(|value| js_sys::Array::from(&value)).ok();
        keys.iter()
            .enumerate()
            .map(|(i, key)| {
                let item = results.as_ref().map(|r| r.get(i as u32));
                let result = match item {
                    Some(value) => match value.as_f64() {
                        Some(0.0) => Ok(Primed::Unchanged),
                        Some(_) => Ok(Primed::Replaced),
                        None => Err(ContentError::io(
                            key,
                            value
                                .as_string()
                                .unwrap_or_else(|| "fetch failed".to_owned()),
                        )),
                    },
                    None => Err(ContentError::io(key, "the batch of requests failed")),
                };
                (key.clone(), result)
            })
            .collect()
    }
}

/// A piece of a file on the network.
#[cfg(target_arch = "wasm32")]
pub struct Part {
    pub bytes: Vec<u8>,
    /// How long the whole file is.
    pub whole: u64,
}

/// Fetches `size` bytes of the file at `url`, from `from` on, or fewer if it ends before that. It asks once and leaves it
/// to the caller to try again. A browser may answer with what it has kept from an earlier visit. With `anew` it asks the
/// server in any case and keeps the new answer, for when the bytes that came before were damaged.
#[cfg(target_arch = "wasm32")]
pub async fn fetch_part(url: &str, from: u64, size: usize, anew: bool) -> Result<Part, String> {
    web::fetch_part(url, from, size, anew).await
}

#[cfg(target_arch = "wasm32")]
mod web {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;

    fn describe(error: JsValue) -> String {
        error
            .as_string()
            .or_else(|| {
                js_sys::Reflect::get(&error, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|message| message.as_string())
            })
            .unwrap_or_else(|| "request failed".to_owned())
    }

    async fn answer(request: &web_sys::Request) -> Result<web_sys::Response, String> {
        let global = js_sys::global();
        let answer = if let Some(window) = global.dyn_ref::<web_sys::Window>() {
            window.fetch_with_request(request)
        } else if let Some(worker) = global.dyn_ref::<web_sys::WorkerGlobalScope>() {
            worker.fetch_with_request(request)
        } else {
            return Err("this environment has no fetch".to_owned());
        };
        let response = JsFuture::from(answer).await.map_err(describe)?;
        let response: web_sys::Response = response
            .dyn_into()
            .map_err(|_| "fetch did not answer with a Response".to_owned())?;
        if !response.ok() {
            return Err(format!(
                "HTTP {} {}",
                response.status(),
                response.status_text()
            ));
        }
        Ok(response)
    }

    async fn body(response: &web_sys::Response) -> Result<js_sys::Uint8Array, String> {
        let buffer = response.array_buffer().map_err(describe)?;
        let buffer = JsFuture::from(buffer).await.map_err(describe)?;
        Ok(js_sys::Uint8Array::new(&buffer))
    }

    /// See [`super::fetch_part`].
    pub async fn fetch_part(
        url: &str,
        from: u64,
        size: usize,
        anew: bool,
    ) -> Result<super::Part, String> {
        if size == 0 {
            return Err("no bytes were asked for".to_owned());
        }
        let headers = web_sys::Headers::new().map_err(describe)?;
        let range = format!("bytes={from}-{}", from + size as u64 - 1);
        headers.set("Range", &range).map_err(describe)?;
        let with = web_sys::RequestInit::new();
        with.set_headers(&headers);
        if anew {
            with.set_cache(web_sys::RequestCache::Reload);
        }
        // Few requests run at once, so one that never ends would keep its place from the others. A slow line of 32 KB a
        // second still gets everything.
        let limit = 30_000 + u32::try_from(size / 32).unwrap_or(u32::MAX).min(600_000);
        with.set_signal(Some(&web_sys::AbortSignal::timeout_with_u32(limit)));
        let request = web_sys::Request::new_with_str_and_init(url, &with).map_err(describe)?;
        let response = answer(&request).await?;
        if response.status() == 206 {
            // "bytes 0-99/1234". A server on another origin may keep it to itself.
            let whole = response.headers().get("content-range").ok().flatten();
            let whole = whole.and_then(|range| range.rsplit('/').next()?.trim().parse().ok());
            let whole = whole.ok_or("the server does not say how long the file is")?;
            let bytes = body(&response).await?.to_vec();
            return Ok(super::Part { bytes, whole });
        }
        // This server knows no ranges and sends everything.
        let all = body(&response).await?;
        let whole = u64::from(all.length());
        let end = whole.min(from + size as u64);
        let bytes = all.subarray(from.min(end) as u32, end as u32).to_vec();
        Ok(super::Part { bytes, whole })
    }

    pub async fn fetch_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        let request = web_sys::Request::new_with_str(url).map_err(describe)?;
        let response = answer(&request).await?;
        if let Ok(Some(length)) = response.headers().get("content-length") {
            if length.trim().parse::<usize>().is_ok_and(|n| n > max_bytes) {
                return Err(format!("larger than the {max_bytes} byte file limit"));
            }
        }
        let array = body(&response).await?;
        if array.length() as usize > max_bytes {
            return Err(format!("larger than the {max_bytes} byte file limit"));
        }
        Ok(array.to_vec())
    }
}

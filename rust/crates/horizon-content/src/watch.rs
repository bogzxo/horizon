//! Notices content that changed on its source and tells the store.
//!
//! Disk (and overlay) sources report when a file was last written. [`ReloadWatcher`] remembers
//! that time for the paths it watches and, when asked, lists the ones that moved so the caller
//! can [`ContentStore::notify_reloaded`] them. Caches listening for that
//! ([`crate::AssetCache::invalidate_on_reload`]) then drop their copy and the next load reads
//! the new bytes. It never spawns a thread: the host polls it from its own loop, which is also
//! the only way it can work in a browser.

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::source::ContentStore;

/// How many paths one watcher follows unless told otherwise.
pub const DEFAULT_MAX_WATCHED: usize = 4096;

/// How often [`ReloadWatcher::poll`] actually looks, in seconds.
pub const DEFAULT_INTERVAL: f32 = 0.5;

#[derive(Debug)]
pub struct ReloadWatcher {
    watched: BTreeMap<String, Option<SystemTime>>,
    max_watched: usize,
    interval: f32,
    elapsed: f32,
}

impl Default for ReloadWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ReloadWatcher {
    pub fn new() -> Self {
        Self {
            watched: BTreeMap::new(),
            max_watched: DEFAULT_MAX_WATCHED,
            interval: DEFAULT_INTERVAL,
            elapsed: 0.0,
        }
    }

    pub fn with_interval(mut self, seconds: f32) -> Self {
        self.interval = seconds.max(0.0);
        self
    }

    pub fn with_limit(mut self, max_watched: usize) -> Self {
        self.max_watched = max_watched;
        self
    }

    pub fn len(&self) -> usize {
        self.watched.len()
    }

    pub fn is_empty(&self) -> bool {
        self.watched.is_empty()
    }

    pub fn is_watching(&self, path: &str) -> bool {
        self.watched.contains_key(path)
    }

    /// Follows `path` from its current write time. Returns false when the limit is reached.
    /// Watching a path again keeps what was remembered.
    pub fn watch(&mut self, store: &ContentStore, path: &str) -> bool {
        if self.watched.contains_key(path) {
            return true;
        }
        if self.watched.len() >= self.max_watched {
            return false;
        }
        self.watched
            .insert(path.to_owned(), store.last_write_time_utc(path));
        true
    }

    /// Follows every file the source lists in `directory`. Returns how many are followed.
    pub fn watch_dir(
        &mut self,
        store: &ContentStore,
        directory: &str,
        pattern: &str,
        recursive: bool,
    ) -> usize {
        let mut added = 0;
        for file in store.enumerate_files(directory, pattern, recursive) {
            if !self.watch(store, &file) {
                break;
            }
            added += 1;
        }
        added
    }

    pub fn unwatch(&mut self, path: &str) -> bool {
        self.watched.remove(path).is_some()
    }

    /// Adds `dt` seconds and, once the interval has passed, returns the paths that changed since
    /// they were last seen (see [`ReloadWatcher::check_now`]).
    pub fn poll(&mut self, store: &ContentStore, dt: f32) -> Vec<String> {
        self.elapsed += dt.max(0.0);
        if self.elapsed < self.interval {
            return Vec::new();
        }
        self.elapsed = 0.0;
        self.check_now(store)
    }

    /// The watched paths whose write time differs from the one remembered (changed, created or
    /// deleted), now remembered at their new time. Sources with no write times never report.
    pub fn check_now(&mut self, store: &ContentStore) -> Vec<String> {
        let mut changed = Vec::new();
        for (path, seen) in &mut self.watched {
            let now = store.last_write_time_utc(path);
            if now != *seen {
                *seen = now;
                changed.push(path.clone());
            }
        }
        changed
    }

    /// [`ReloadWatcher::poll`], then tells the store about each change. Returns how many.
    /// Do not call it while holding a lock a reload listener also takes.
    pub fn poll_and_notify(&mut self, store: &ContentStore, dt: f32) -> usize {
        let changed = self.poll(store, dt);
        for path in &changed {
            store.notify_reloaded(path);
        }
        changed.len()
    }
}

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::source::{ContentStore, ListenerId};

thread_local! {
    static CURRENT: RefCell<Option<AssetScope>> = const { RefCell::new(None) };
    static GLOBAL: Cell<bool> = const { Cell::new(false) };
}

/// Says who the assets that are made belong to. While a scope is entered
/// (see [`AssetScope::enter`]) every asset a cache stores without naming a scope is that
/// scope's. Releasing the scope with [`AssetCache::release_scope`] frees what only it used.
/// With no scope entered assets belong to nobody and stay until removed by hand.
///
/// Clones are the same scope: they share an identity and a released flag.
#[derive(Debug, Clone)]
pub struct AssetScope {
    id: u64,
    name: String,
    released: Arc<AtomicBool>,
    finalizers: Arc<Finalizers>,
}

type Finalizer = Box<dyn FnOnce() + Send>;

/// What runs when the scope ends: the counterpart of C# asset finalizers, for things a cache
/// entry's drop cannot free (a GPU object, a registered listener, a file handle).
#[derive(Default)]
struct Finalizers {
    done: AtomicBool,
    list: Mutex<Vec<Finalizer>>,
}

impl std::fmt::Debug for Finalizers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Finalizers")
            .field("done", &self.done.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl PartialEq for AssetScope {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for AssetScope {}

impl Hash for AssetScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl AssetScope {
    pub fn new(name: impl Into<String>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name: name.into(),
            released: Arc::new(AtomicBool::new(false)),
            finalizers: Arc::new(Finalizers::default()),
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the scope has been released. What is made in it after that is nobody's.
    pub fn is_released(&self) -> bool {
        self.released.load(Ordering::Acquire)
    }

    /// Marks the scope as released (done by [`AssetCache::release_scope`]).
    pub fn mark_released(&self) {
        self.released.store(true, Ordering::Release);
    }

    /// Runs `finalizer` when the scope is finalized (see [`AssetScope::finalize`]), after the
    /// ones added later. Added to a scope that is already finalized, it runs at once.
    pub fn on_release(&self, finalizer: impl FnOnce() + Send + 'static) {
        let mut list = self
            .finalizers
            .list
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.finalizers.done.load(Ordering::Acquire) {
            drop(list);
            run_guarded(Box::new(finalizer));
        } else {
            list.push(Box::new(finalizer));
        }
    }

    /// Ends the scope: marks it released and runs its finalizers, newest first, once. Returns
    /// how many ran (0 on every call after the first). Release the scope in every cache first
    /// ([`AssetCache::release_scope`]) so finalizers see them already empty of it. A finalizer
    /// that panics does not stop the rest.
    pub fn finalize(&self) -> usize {
        self.mark_released();
        let batch = {
            let mut list = self
                .finalizers
                .list
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if self.finalizers.done.swap(true, Ordering::AcqRel) {
                return 0;
            }
            std::mem::take(&mut *list)
        };
        let count = batch.len();
        for finalizer in batch.into_iter().rev() {
            run_guarded(finalizer);
        }
        count
    }

    /// The scope entered on this thread right now, `None` if assets belong to nobody.
    pub fn current() -> Option<AssetScope> {
        CURRENT.with(|current| current.borrow().clone())
    }

    /// Whether what is made right now is shared on purpose (see [`AssetScope::enter_global`]).
    pub fn is_global() -> bool {
        GLOBAL.with(Cell::get)
    }

    /// Has everything made on this thread from here on belong to this scope, until the guard
    /// is dropped. Scopes nest: leaving one goes back to whichever was entered before it.
    /// A released scope enters as no scope at all.
    pub fn enter(&self) -> AssetScopeGuard {
        let entered = (!self.is_released()).then(|| self.clone());
        AssetScopeGuard::swap(entered, false)
    }

    /// Has everything made from here on belong to nobody, whatever scope is entered. For what
    /// is made once and shared by everything after it.
    pub fn enter_global() -> AssetScopeGuard {
        AssetScopeGuard::swap(None, true)
    }
}

fn run_guarded(finalizer: Finalizer) {
    // A finalizer runs where the scope was dropped, often a destructor: a panic there must not
    // take the others (or the process) with it.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(finalizer));
}

/// Puts back the scope that was entered before, when dropped.
#[derive(Debug)]
#[must_use = "the scope is left when the guard is dropped"]
pub struct AssetScopeGuard {
    previous: Option<AssetScope>,
    previous_global: bool,
}

impl AssetScopeGuard {
    fn swap(entered: Option<AssetScope>, global: bool) -> Self {
        let previous = CURRENT.with(|current| current.replace(entered));
        let previous_global = GLOBAL.with(|flag| flag.replace(global));
        Self {
            previous,
            previous_global,
        }
    }
}

impl Drop for AssetScopeGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        CURRENT.with(|current| *current.borrow_mut() = previous);
        GLOBAL.with(|flag| flag.set(self.previous_global));
    }
}

#[derive(Debug)]
pub struct AssetHandle<T> {
    pub key: String,
    pub value: Arc<T>,
}

impl<T> Clone for AssetHandle<T> {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            value: Arc::clone(&self.value),
        }
    }
}

#[derive(Debug)]
struct Entry<T> {
    value: Arc<T>,
    scopes: HashSet<u64>,
    pinned: bool,
}

/// Who an asset stored right now belongs to.
enum Owner {
    Scope(u64),
    Nobody,
}

impl Owner {
    /// An explicit live scope, else the scope entered on this thread, else nobody (pinned).
    fn of(scope: Option<&AssetScope>) -> Self {
        let scope = match scope {
            Some(scope) if !scope.is_released() => Some(scope.id),
            Some(_) => None,
            None => CURRENT.with(|current| current.borrow().as_ref().map(|s| s.id)),
        };
        scope.map_or(Self::Nobody, Self::Scope)
    }

    fn attach<T>(&self, entry: &mut Entry<T>) {
        match self {
            Self::Scope(id) => {
                entry.scopes.insert(*id);
            }
            Self::Nobody => entry.pinned = true,
        }
    }
}

/// A cache of decoded assets by key (usually a [`ContentStore`] cache key), shared by the
/// scopes that use them.
#[derive(Debug)]
pub struct AssetCache<T> {
    inner: Mutex<HashMap<String, Entry<T>>>,
}

impl<T> Default for AssetCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> AssetCache<T> {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn map(&self) -> MutexGuard<'_, HashMap<String, Entry<T>>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, key: &str) -> Option<Arc<T>> {
        self.map().get(key).map(|e| Arc::clone(&e.value))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map().contains_key(key)
    }

    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.map().is_empty()
    }

    /// All that is in it now, in no order.
    pub fn values(&self) -> Vec<Arc<T>> {
        self.map().values().map(|entry| Arc::clone(&entry.value)).collect()
    }

    /// Inserts or replaces an asset. With no scope given, the scope entered on this thread owns
    /// it, and with none entered the asset is pinned until removed by hand.
    pub fn insert(
        &self,
        key: impl Into<String>,
        value: T,
        scope: Option<&AssetScope>,
    ) -> AssetHandle<T> {
        let key = key.into();
        let value = Arc::new(value);
        let owner = Owner::of(scope);
        // What was there is dropped after the lock is let go: an asset's drop may ask this cache
        let replaced = {
            let mut map = self.map();
            let entry = map.entry(key.clone()).or_insert_with(|| Entry {
                value: Arc::clone(&value),
                scopes: HashSet::new(),
                pinned: false,
            });
            let replaced = std::mem::replace(&mut entry.value, Arc::clone(&value));
            owner.attach(entry);
            replaced
        };
        drop(replaced);
        AssetHandle { key, value }
    }

    /// Gets the asset noting that `scope` uses it, or loads it first when absent.
    /// The loader runs outside the lock.
    pub fn get_or_load<E, F>(
        &self,
        key: impl Into<String>,
        scope: Option<&AssetScope>,
        loader: F,
    ) -> Result<AssetHandle<T>, E>
    where
        F: FnOnce(&str) -> Result<T, E>,
    {
        let key = key.into();
        let owner = Owner::of(scope);
        {
            let mut map = self.map();
            if let Some(entry) = map.get_mut(&key) {
                owner.attach(entry);
                return Ok(AssetHandle {
                    value: Arc::clone(&entry.value),
                    key,
                });
            }
        }
        let value = loader(&key)?;
        Ok(self.insert(key, value, scope))
    }

    /// Borrowed-key counterpart of [`AssetCache::get_or_load`]: avoids allocating a `String`
    /// for callers that construct a temporary key buffer on warmed hits.
    pub fn get_or_load_by_key<E, F>(
        &self,
        key: &str,
        scope: Option<&AssetScope>,
        loader: F,
    ) -> Result<AssetHandle<T>, E>
    where
        F: FnOnce(&str) -> Result<T, E>,
    {
        let owner = Owner::of(scope);
        {
            let mut map = self.map();
            if let Some(entry) = map.get_mut(key) {
                owner.attach(entry);
                return Ok(AssetHandle {
                    value: Arc::clone(&entry.value),
                    key: key.to_owned(),
                });
            }
        }
        let value = loader(key)?;
        Ok(self.insert(key.to_owned(), value, scope))
    }

    /// Takes out of the map what `doomed` says, to be dropped by the caller once the lock is let go:
    /// an asset's drop may call back into this cache, which would wait for the lock it is dropped under.
    fn take_where(
        map: &mut HashMap<String, Entry<T>>,
        mut doomed: impl FnMut(&str, &mut Entry<T>) -> bool,
    ) -> Vec<Entry<T>> {
        let keys: Vec<String> = map
            .iter_mut()
            .filter_map(|(key, entry)| doomed(key, entry).then(|| key.clone()))
            .collect();
        keys.iter().filter_map(|key| map.remove(key)).collect()
    }

    /// Invalidates a named asset (for reload). Returns true if present.
    pub fn invalidate(&self, key: &str) -> bool {
        let removed = self.map().remove(key);
        removed.is_some()
    }

    /// Invalidates all assets whose key starts with `prefix` (directory/package refresh).
    pub fn invalidate_prefix(&self, prefix: &str) -> usize {
        let removed = Self::take_where(&mut self.map(), |key, _| key.starts_with(prefix));
        removed.len()
    }

    /// Invalidates every entry cached for a resolved content `path`, whichever installed
    /// source version it was keyed under (keys look like `3|Assets/a.png`, optionally with a
    /// trailing `|<mtime>`).
    pub fn invalidate_path(&self, path: &str) -> usize {
        let exact = format!("|{path}");
        let with_stamp = format!("|{path}|");
        let removed = Self::take_where(&mut self.map(), |key, _| {
            key == path || key.ends_with(&exact) || key.contains(&with_stamp)
        });
        removed.len()
    }

    /// Replaces the value of a cached asset and keeps who owns it, whichever scope (if any) the reload
    /// is made in: a scene's asset that a watcher reloads is still the scene's, and a pinned one stays
    /// pinned. A scope that is given or entered becomes one of its owners. One that was never cached is
    /// owned like [`AssetCache::insert`] would own it.
    pub fn reload(
        &self,
        key: impl Into<String>,
        value: T,
        scope: Option<&AssetScope>,
    ) -> AssetHandle<T> {
        let key = key.into();
        let value = Arc::new(value);
        let owner = Owner::of(scope);
        let replaced = {
            let mut map = self.map();
            match map.get_mut(&key) {
                Some(entry) => {
                    if let Owner::Scope(id) = owner {
                        entry.scopes.insert(id);
                    }
                    Some(std::mem::replace(&mut entry.value, Arc::clone(&value)))
                }
                None => {
                    let mut entry = Entry {
                        value: Arc::clone(&value),
                        scopes: HashSet::new(),
                        pinned: false,
                    };
                    owner.attach(&mut entry);
                    map.insert(key.clone(), entry);
                    None
                }
            }
        };
        drop(replaced);
        AssetHandle { key, value }
    }

    /// Releases all assets owned only by `scope` (not pinned, not used by another scope), and
    /// marks the scope released. Returns how many were dropped.
    pub fn release_scope(&self, scope: &AssetScope) -> usize {
        scope.mark_released();
        let removed = Self::take_where(&mut self.map(), |_, entry| {
            entry.scopes.remove(&scope.id);
            !entry.pinned && entry.scopes.is_empty()
        });
        removed.len()
    }

    pub fn clear(&self) {
        let removed = std::mem::take(&mut *self.map());
        drop(removed);
    }
}

impl<T: Send + Sync + 'static> AssetCache<T> {
    /// Drops cached assets whenever `store` reports their content as reloaded
    /// (see [`ContentStore::notify_reloaded`]). Remove the subscription with
    /// [`ContentStore::off_reloaded`].
    pub fn invalidate_on_reload(self: &Arc<Self>, store: &Arc<ContentStore>) -> ListenerId {
        let cache = Arc::downgrade(self);
        let store_ref = Arc::downgrade(store);
        store.on_reloaded(Arc::new(move |path| {
            let (Some(cache), Some(store)) = (cache.upgrade(), store_ref.upgrade()) else {
                return;
            };
            cache.invalidate_path(&store.resolve_path(path));
        }))
    }
}

use std::sync::Arc;

use horizon_content::source::ListenerId;
use horizon_content::{AssetCache, AssetScope, ContentSource, ContentStore};

use crate::{AudioError, Sound};

/// Scoped cache of decoded [`Sound`] clips backed by [`horizon_content::AssetCache`].
///
/// Mirrors C#'s `Sound.Load` / `Sound.Forget` / `Sound.Invalidate` without static globals,
/// keying entries by [`ContentStore`] identity and optionally invalidating on live content reloads.
#[derive(Debug, Clone, Default)]
pub struct SoundCache {
    cache: Arc<AssetCache<Sound>>,
}

impl SoundCache {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(AssetCache::new()),
        }
    }

    pub fn inner(&self) -> &Arc<AssetCache<Sound>> {
        &self.cache
    }

    /// Loads and caches a sound from `store` using `store.cache_key(path)`.
    pub fn load_from_store(
        &self,
        store: &ContentStore,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Sound, AudioError> {
        let found = store.find(path);
        let handle = self.cache.get_or_load_by_key(&found.key, scope, |_| {
            let bytes = found
                .read_bytes()
                .map_err(|e| AudioError::Decode(format!("couldn't read '{path}': {e}")))?;
            Sound::from_bytes(&bytes, found.path.clone())
        })?;
        Ok((*handle.value).clone())
    }

    /// Loads and caches a sound from a [`ContentSource`] keyed by source identity and resolved path,
    /// matching C# `Sound.Load` isolation across distinct sources sharing the same path.
    ///
    /// Sources with unknown identity (`source.source_id() == 0`) bypass the shared cache so two
    /// arbitrary third-party implementations can never collide or return stale/wrong audio.
    /// Callers that want caching for custom sources should implement [`ContentSource::source_id`]
    /// using `horizon_content::source::next_source_id()`, or load through [`ContentStore`] via
    /// [`SoundCache::load_from_store`].
    pub fn load_from_source(
        &self,
        source: &dyn ContentSource,
        path: &str,
        scope: Option<&AssetScope>,
    ) -> Result<Sound, AudioError> {
        let resolved = source.resolve_path(path);
        let source_id = source.source_id();
        if source_id == 0 {
            return Sound::load_from_source(source, &resolved);
        }
        // Format into a stack buffer for typical paths to avoid an extra heap allocation for the
        // cache key on warmed loads.
        const STACK_CAP: usize = 256;
        let mut stack = [0u8; STACK_CAP];
        let mut cursor = std::io::Cursor::new(&mut stack[..]);
        let handle = if std::io::Write::write_fmt(
            &mut cursor,
            format_args!("src:{source_id}|{resolved}"),
        )
        .is_ok()
        {
            let len = cursor.position() as usize;
            // SAFETY-free: we only wrote valid UTF-8 ("src:", ASCII digits, "|", and `&str`).
            let key = std::str::from_utf8(&stack[..len]).expect("ASCII prefix + UTF-8 path");
            self.cache.get_or_load_by_key(key, scope, |_| {
                Sound::load_from_source(source, &resolved)
            })?
        } else {
            let key = format!("src:{source_id}|{resolved}");
            self.cache.get_or_load(key, scope, |_| {
                Sound::load_from_source(source, &resolved)
            })?
        };
        Ok((*handle.value).clone())
    }

    /// Removes cached entries matching `path` in `store`.
    pub fn invalidate(&self, store: &ContentStore, path: &str) -> usize {
        self.cache.invalidate_path(&store.resolve_path(path))
    }

    /// Clears every cached sound.
    pub fn forget(&self) {
        self.cache.clear();
    }

    /// Releases sounds owned solely by `scope`.
    pub fn release_scope(&self, scope: &AssetScope) -> usize {
        self.cache.release_scope(scope)
    }

    /// Subscribes this cache to live reload notifications on `store`.
    pub fn attach_reload(&self, store: &Arc<ContentStore>) -> ListenerId {
        self.cache.invalidate_on_reload(store)
    }
}

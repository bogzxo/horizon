//! What a cache, a store and a language do when the code they call back into them: an asset whose drop
//! asks the cache it was in, a listener that subscribes or leaves while it is being told, a reload that
//! must not change who owns an asset. Nothing here reads a file; the files are in `content_contracts.rs`
//! and the root `tests/content_workflows.rs`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use horizon_content::{AssetCache, AssetScope, ContentStore, Localization, MemorySource};

/// Runs `work` on its own thread and fails the test if it has not finished, which is what a lock
/// that is taken twice on one thread looks like.
fn finishes<R: Send + 'static>(what: &str, work: impl FnOnce() -> R + Send + 'static) -> R {
    let (sent, received) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sent.send(work());
    });
    received
        .recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("{what} did not finish: the cache was locked while it ran"))
}

/// An asset that asks the cache it was in how many assets there are when it is dropped, the way
/// one that unregisters itself or logs what is left does.
struct Asking {
    cache: Weak<AssetCache<Asking>>,
    asked: Arc<AtomicUsize>,
}

impl Drop for Asking {
    fn drop(&mut self) {
        if let Some(cache) = self.cache.upgrade() {
            // Takes the cache's lock, so it would wait for itself if the cache dropped this
            // while it was held
            let _ = cache.len();
            let _ = cache.contains("anything");
            self.asked.fetch_add(1, Ordering::SeqCst);
        }
    }
}

fn asking(cache: &Arc<AssetCache<Asking>>, asked: &Arc<AtomicUsize>) -> Asking {
    Asking {
        cache: Arc::downgrade(cache),
        asked: asked.clone(),
    }
}

#[test]
fn an_asset_that_asks_the_cache_when_it_is_dropped_does_not_wait_for_it() {
    let cache = Arc::new(AssetCache::<Asking>::new());
    let asked = Arc::new(AtomicUsize::new(0));
    let scope = AssetScope::new("scene");
    cache.insert("a/one", asking(&cache, &asked), Some(&scope));
    cache.insert("a/two", asking(&cache, &asked), Some(&scope));
    cache.insert("b/three", asking(&cache, &asked), Some(&scope));
    cache.insert("c/four", asking(&cache, &asked), Some(&scope));
    cache.insert("5|d/five", asking(&cache, &asked), Some(&scope));
    cache.insert("6", asking(&cache, &asked), Some(&scope));

    let (c, a) = (cache.clone(), asked.clone());
    finishes("storing an asset again", move || {
        c.insert("6", asking(&c, &a), None);
    });
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "the replaced asset was dropped"
    );

    let c = cache.clone();
    assert_eq!(
        finishes("invalidating a key", move || c.invalidate("a/one")),
        true
    );
    let c = cache.clone();
    assert_eq!(
        finishes("invalidating a prefix", move || c.invalidate_prefix("a/")),
        1
    );
    let c = cache.clone();
    assert_eq!(
        finishes("invalidating a path", move || c.invalidate_path("d/five")),
        1
    );
    assert_eq!(asked.load(Ordering::SeqCst), 4);

    let (c, s) = (cache.clone(), scope.clone());
    // "6" was pinned by the store without a scope, the others are the scope's alone
    assert_eq!(
        finishes("releasing a scope", move || c.release_scope(&s)),
        2
    );
    assert_eq!(asked.load(Ordering::SeqCst), 6);

    let c = cache.clone();
    finishes("clearing", move || c.clear());
    assert_eq!(asked.load(Ordering::SeqCst), 7);
    assert!(cache.is_empty());
}

#[test]
fn a_reload_changes_the_value_and_not_who_owns_it() {
    let cache = AssetCache::<String>::new();
    let scene = AssetScope::new("scene");
    cache.insert("k", "old".to_owned(), Some(&scene));

    // a reload that nobody scoped (a watcher's, an editor's) is no reason for the asset to outlive the scene
    let reloaded = cache.reload("k", "new".to_owned(), None);
    assert_eq!(*reloaded.value, "new");
    assert_eq!(cache.get("k").as_deref().map(String::as_str), Some("new"));
    assert_eq!(cache.release_scope(&scene), 1, "the scene still owned it");
    assert!(cache.is_empty());

    // one that was pinned stays pinned, a scope entering does not take it from nobody
    cache.insert("p", "pinned".to_owned(), None);
    let other = AssetScope::new("other");
    cache.reload("p", "again".to_owned(), Some(&other));
    assert_eq!(cache.release_scope(&other), 0);
    assert_eq!(cache.get("p").as_deref().map(String::as_str), Some("again"));

    // one that was never cached belongs to whoever reloads it, like a store
    let late = AssetScope::new("late");
    cache.reload("n", "first".to_owned(), Some(&late));
    assert_eq!(cache.release_scope(&late), 1);
    cache.reload("m", "pinned".to_owned(), None);
    assert!(cache.contains("m"));
}

#[test]
fn a_reload_in_an_entered_scope_adds_that_scope_as_an_owner() {
    let cache = AssetCache::<String>::new();
    let (a, b) = (AssetScope::new("a"), AssetScope::new("b"));
    cache.insert("k", "old".to_owned(), Some(&a));
    {
        let _in = b.enter();
        cache.reload("k", "new".to_owned(), None);
    }
    assert_eq!(cache.release_scope(&a), 0, "b still uses it");
    assert_eq!(cache.release_scope(&b), 1);
}

#[test]
fn a_finalizer_may_use_the_cache_and_the_scope_it_belongs_to() {
    let cache = Arc::new(AssetCache::<String>::new());
    let scope = AssetScope::new("scene");
    cache.insert("k", "v".to_owned(), Some(&scope));
    let seen = Arc::new(Mutex::new(Vec::new()));

    let (c, s, log) = (cache.clone(), scope.clone(), seen.clone());
    scope.on_release(move || {
        // the scope is finalizing: another finalizer may be added and runs at once, finalizing again is a no-op
        let inner = log.clone();
        s.on_release(move || inner.lock().unwrap().push("late"));
        log.lock().unwrap().push(if s.finalize() == 0 {
            "again: none"
        } else {
            "again: some"
        });
        log.lock()
            .unwrap()
            .push(if c.is_empty() { "empty" } else { "not empty" });
    });

    let (c, s) = (cache.clone(), scope.clone());
    finishes("releasing", move || {
        c.release_scope(&s);
        s.finalize()
    });
    assert_eq!(*seen.lock().unwrap(), ["late", "again: none", "empty"]);
}

#[test]
fn a_reload_listener_that_subscribes_or_leaves_while_it_is_told_does_not_stall_the_notice() {
    let store = Arc::new(ContentStore::new(Arc::new(MemorySource::new())));
    let heard = Arc::new(Mutex::new(Vec::<String>::new()));

    let second = {
        let heard = heard.clone();
        store.on_reloaded(Arc::new(move |path| {
            heard.lock().unwrap().push(format!("second {path}"))
        }))
    };
    let (weak, log) = (Arc::downgrade(&store), heard.clone());
    store.on_reloaded(Arc::new(move |path| {
        let store = weak.upgrade().unwrap();
        log.lock().unwrap().push(format!("first {path}"));
        // leaving and joining while told: the notice in progress is the list as it was
        store.off_reloaded(second);
        let late = log.clone();
        store.on_reloaded(Arc::new(move |path| {
            late.lock().unwrap().push(format!("late {path}"))
        }));
    }));

    let s = store.clone();
    finishes("notifying", move || s.notify_reloaded("a.png"));
    assert_eq!(*heard.lock().unwrap(), ["second a.png", "first a.png"]);
    // the one that left hears nothing more, the one that joined hears the next
    heard.lock().unwrap().clear();
    let s = store.clone();
    finishes("notifying again", move || s.notify_reloaded("b.png"));
    let heard = heard.lock().unwrap();
    assert!(
        !heard.iter().any(|line| line.starts_with("second")),
        "{heard:?}"
    );
    assert!(heard.contains(&"late b.png".to_owned()), "{heard:?}");
}

#[test]
fn a_language_tells_its_listeners_in_order_and_stops_telling_one_that_left() {
    let source = MemorySource::from_entries([
        ("l/en-gb.hor", "let strings = { hi: \"Hello\" };"),
        ("l/fr-fr.hor", "let strings = { hi: \"Bonjour\" };"),
    ])
    .unwrap();
    let store = Arc::new(ContentStore::new(Arc::new(source)));
    let mut loc = Localization::new();
    let heard = Arc::new(Mutex::new(Vec::<&'static str>::new()));

    let (first, second) = (heard.clone(), heard.clone());
    let first = loc.on_changed(Arc::new(move || first.lock().unwrap().push("first")));
    loc.on_changed(Arc::new(move || second.lock().unwrap().push("second")));

    loc.load(&*store.source(), "l", "en-gb").unwrap();
    assert_eq!(*heard.lock().unwrap(), ["first", "second"]);
    assert_eq!(
        loc.in_language(&store, "fr-fr", "hi").as_deref(),
        Some("Bonjour")
    );
    assert!(loc.off_changed(first));
    assert!(!loc.off_changed(first));
    heard.lock().unwrap().clear();
    loc.load(&*store.source(), "l", "fr-fr").unwrap();
    assert_eq!(
        *heard.lock().unwrap(),
        ["second"],
        "the one that left hears no more"
    );
    assert_eq!(loc.get("hi"), "Bonjour");
}

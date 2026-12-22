//! End-to-end content pipeline reference checks covering C# `ContentSource`, `AssetStore`,
//! localization, reload preservation, pending/failed states, and real packaged `Fighter2D` assets.
#![cfg(feature = "assets")]

mod portable {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use horizon::content::{
        AssetCache, AssetScope, ContentError, ContentSource, ContentStore, LoadState, Localization,
        MemorySource, OverlaySource, Primed, PrimedSource,
    };

    #[test]
    fn missing_pending_and_failed_assets_distinguished_through_store() {
        let primed = PrimedSource::with_limit(32);
        let store = ContentStore::new(Arc::new(primed.clone()));

        // Missing before any fetch starts.
        assert_eq!(store.load_state("data/cfg.hor"), LoadState::Missing);
        assert!(matches!(
            store.explain_missing("data/cfg.hor", ContentError::not_found("data/cfg.hor")),
            ContentError::NotFound { .. }
        ));

        // Pending while fetch is in flight.
        primed.mark_pending("data/cfg.hor").unwrap();
        assert_eq!(store.load_state("data/cfg.hor"), LoadState::Pending);
        assert!(matches!(
            store.explain_missing("data/cfg.hor", ContentError::not_found("data/cfg.hor")),
            ContentError::Pending { .. }
        ));

        // Failed fetch preserves reason until bytes arrive.
        primed.mark_failed("data/cfg.hor", "HTTP 503");
        assert_eq!(
            store.load_state("data/cfg.hor"),
            LoadState::Failed("HTTP 503".into())
        );
        assert!(matches!(
            store.explain_missing("data/cfg.hor", ContentError::not_found("data/cfg.hor")),
            ContentError::Io { .. }
        ));

        // Valid prime makes asset readable and clears failure.
        assert_eq!(
            primed.prime("data/cfg.hor", b"v1".to_vec()).unwrap(),
            Primed::Added
        );
        assert_eq!(store.load_state("data/cfg.hor"), LoadState::Loaded);
        assert_eq!(store.read_bytes("data/cfg.hor").unwrap(), b"v1");

        // Failed refresh and oversized prime preserve previously usable bytes.
        primed.mark_failed("data/cfg.hor", "timeout");
        assert_eq!(store.load_state("data/cfg.hor"), LoadState::Loaded);
        assert_eq!(store.read_bytes("data/cfg.hor").unwrap(), b"v1");
        assert!(primed.prime("data/cfg.hor", vec![b'x'; 64]).is_err());
        assert_eq!(store.read_bytes("data/cfg.hor").unwrap(), b"v1");

        // Valid reload replaces bytes cleanly.
        assert_eq!(
            primed.prime("data/cfg.hor", b"v2".to_vec()).unwrap(),
            Primed::Replaced
        );
        assert_eq!(store.read_bytes("data/cfg.hor").unwrap(), b"v2");
    }

    #[test]
    fn overlay_reports_best_state_and_distinct_source_ids() {
        let low = MemorySource::from_entries([("a.txt", b"packed".to_vec())]).unwrap();
        let primed = PrimedSource::new();
        primed.mark_pending("b.txt").unwrap();
        let overlay = OverlaySource::new(vec![Box::new(primed.clone()), Box::new(low.clone())]).unwrap();

        assert_ne!(low.source_id(), 0);
        assert_ne!(primed.source_id(), 0);
        assert_ne!(overlay.source_id(), 0);
        assert_ne!(low.source_id(), primed.source_id());
        assert_ne!(overlay.source_id(), low.source_id());

        assert_eq!(overlay.load_state("a.txt"), LoadState::Loaded);
        assert_eq!(overlay.load_state("b.txt"), LoadState::Pending);
        assert_eq!(overlay.load_state("missing.txt"), LoadState::Missing);

        // Loose override takes precedence once primed.
        primed.prime("a.txt", b"loose".to_vec()).unwrap();
        let mut buf = Vec::new();
        overlay
            .open_read("a.txt")
            .unwrap()
            .read_to_end(&mut buf)
            .unwrap();
        assert_eq!(buf, b"loose");
    }

    #[test]
    fn asset_cache_ownership_and_failed_reload_preserve_usable_asset() {
        let cache: Arc<AssetCache<String>> = Arc::new(AssetCache::new());
        let scope_a = AssetScope::new("scene_a");
        let scope_b = AssetScope::new("scene_b");
        let src = MemorySource::from_entries([("art/hero.txt", b"v1".to_vec())]).unwrap();
        let store = Arc::new(ContentStore::new(Arc::new(src)));
        let _sub = cache.invalidate_on_reload(&store);

        let key = store.cache_key("art/hero.txt");
        let shared = cache
            .get_or_load(key.clone(), Some(&scope_a), |_| Ok::<_, &str>("v1".into()))
            .unwrap();
        let _ = cache
            .get_or_load(key.clone(), Some(&scope_b), |_| Ok::<_, &str>("bad".into()))
            .unwrap();
        let exclusive = cache
            .get_or_load("exclusive", Some(&scope_a), |_| Ok::<_, &str>("only_a".into()))
            .unwrap();

        // Reload keeps scene ownership instead of pinning when no scope is entered.
        let reloaded = cache.reload(key.clone(), "v2".into(), None);
        assert_eq!(reloaded.value.as_str(), "v2");

        // Releasing scope A drops only A's exclusive asset; shared remains owned by scope B.
        assert_eq!(cache.release_scope(&scope_a), 1);
        assert!(!cache.contains("exclusive"));
        assert_eq!(exclusive.value.as_str(), "only_a");
        assert!(cache.contains(&key));

        // Failed reload after invalidation leaves cache empty and prior handle usable.
        store.notify_reloaded("art/hero.txt");
        assert!(!cache.contains(&key));
        assert_eq!(shared.value.as_str(), "v1");
        assert_eq!(reloaded.value.as_str(), "v2");
        assert!(
            cache
                .get_or_load(key.clone(), Some(&scope_b), |_| Err::<String, _>("decode failed"))
                .is_err()
        );
        assert!(!cache.contains(&key));

        // Releasing scope B succeeds with 0 leftovers.
        assert_eq!(cache.release_scope(&scope_b), 0);
    }

    #[test]
    fn scope_finalize_runs_newest_first_even_when_a_finalizer_panics() {
        let scope = AssetScope::new("cleanup");
        let order = Arc::new(std::sync::Mutex::new(Vec::new()));
        let o1 = order.clone();
        scope.on_release(move || o1.lock().unwrap().push(1));
        scope.on_release(|| panic!("expected finalizer failure"));
        let o3 = order.clone();
        scope.on_release(move || o3.lock().unwrap().push(3));

        assert_eq!(scope.finalize(), 3);
        assert_eq!(scope.finalize(), 0);
        assert_eq!(*order.lock().unwrap(), vec![3, 1]);
    }

    #[test]
    fn pending_other_language_is_not_negatively_cached() {
        let primed = PrimedSource::new();
        primed
            .prime(
                "lang/en-gb.hor",
                br#"let strings = { menu: { quit: "Quit" } }"#.to_vec(),
            )
            .unwrap();
        primed.mark_pending("lang/fr-fr.hor").unwrap();
        let store = ContentStore::new(Arc::new(primed.clone()));
        let mut loc = Localization::new();
        let changed = Arc::new(AtomicUsize::new(0));
        let c = changed.clone();
        loc.on_changed(Arc::new(move || {
            c.fetch_add(1, Ordering::AcqRel);
        }));

        loc.load(&*store.source(), "lang", "en-gb").unwrap();
        assert_eq!(changed.load(Ordering::Acquire), 1);
        assert_eq!(loc.in_language(&store, "fr-fr", "menu.quit"), None);

        // Once the pending file arrives, in_language resolves it without disturbing loaded en-gb.
        primed
            .prime(
                "lang/fr-fr.hor",
                br#"let strings = { menu: { quit: "Quitter" } }"#.to_vec(),
            )
            .unwrap();
        assert_eq!(
            loc.in_language(&store, "fr-fr", "menu.quit").as_deref(),
            Some("Quitter")
        );
        assert_eq!(loc.get("menu.quit"), "Quit");
        assert_eq!(changed.load(Ordering::Acquire), 1);
    }

    use std::io::Read;
}

#[cfg(not(target_arch = "wasm32"))]
#[path = "support/fighter2d.rs"]
mod fighter2d;

#[cfg(not(target_arch = "wasm32"))]
mod native_disk {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime};

    use horizon::content::{
        ContentStore, DiskSource, Localization, MemorySource, OverlaySource, ReloadWatcher,
    };

    fn fighter_assets() -> PathBuf {
        super::fighter2d::assets("")
    }

    struct IsolatedDir {
        root: PathBuf,
        files: Mutex<Vec<PathBuf>>,
    }

    impl IsolatedDir {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!(
                "horizon-content-pipeline-{}-{name}",
                std::process::id()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self {
                root,
                files: Mutex::new(Vec::new()),
            }
        }

        fn write(&self, rel: &str, bytes: &[u8], version: u64) -> PathBuf {
            let path = self.root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(SystemTime::now() + Duration::from_secs(2 * version))
                .unwrap();
            let mut files = self.files.lock().unwrap();
            if !files.contains(&path) {
                files.push(path.clone());
            }
            path
        }

        fn remove(&self, rel: &str) {
            let _ = std::fs::remove_file(self.root.join(rel));
        }
    }

    impl Drop for IsolatedDir {
        fn drop(&mut self) {
            for f in self.files.lock().unwrap().iter() {
                let _ = std::fs::remove_file(f);
            }
            let mut dirs: Vec<PathBuf> = self
                .files
                .lock()
                .unwrap()
                .iter()
                .flat_map(|f| f.ancestors().skip(1).map(Path::to_path_buf).collect::<Vec<_>>())
                .filter(|d| d.starts_with(&self.root))
                .collect();
            dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
            dirs.dedup();
            for d in dirs {
                let _ = std::fs::remove_dir(d);
            }
            let _ = std::fs::remove_dir(&self.root);
        }
    }

    #[test]
    #[cfg_attr(
        not(fighter2d),
        ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
    )]
    fn loose_vs_packed_disk_overlay_precedence_and_removal() {
        let loose = IsolatedDir::new("overlay");
        let packed_bytes = std::fs::read(fighter_assets().join("data/maps.hor")).unwrap();
        let packed = MemorySource::from_entries([("data/maps.hor", packed_bytes.clone())]).unwrap();
        let disk = DiskSource::with_root(&loose.root);
        let overlay = OverlaySource::new(vec![Box::new(disk), Box::new(packed)]).unwrap();
        let store = ContentStore::new(Arc::new(overlay));

        // Initially falls through to packed bytes.
        assert_eq!(store.read_bytes("data/maps.hor").unwrap(), packed_bytes);

        // Loose file overrides packed file and deduplicates listing.
        loose.write("data/maps.hor", b"loose-v1", 1);
        assert_eq!(store.read_bytes("data/maps.hor").unwrap(), b"loose-v1");
        let files = store.enumerate_files("data", "*.hor", false);
        assert_eq!(files.len(), 1);
        let key_v1 = store.cache_key_with_mtime("data/maps.hor");

        loose.write("data/maps.hor", b"loose-v2", 2);
        let key_v2 = store.cache_key_with_mtime("data/maps.hor");
        assert_ne!(key_v1, key_v2);

        // Removing loose file restores packed bytes.
        loose.remove("data/maps.hor");
        assert_eq!(store.read_bytes("data/maps.hor").unwrap(), packed_bytes);
    }

    #[test]
    fn hot_reload_invalidates_and_failed_reload_preserves_usable_localization() {
        let loose = IsolatedDir::new("loc-reload");
        loose.write(
            "lang/en-gb.hor",
            br#"let strings = { greeting: "Hello v1" }"#,
            1,
        );
        let store = Arc::new(ContentStore::new(Arc::new(DiskSource::with_root(
            &loose.root,
        ))));
        let mut watcher = ReloadWatcher::new().with_interval(0.0);
        watcher.watch(&store, "lang/en-gb.hor");

        let mut loc = Localization::new();
        let events = Arc::new(AtomicUsize::new(0));
        let e = events.clone();
        loc.on_changed(Arc::new(move || {
            e.fetch_add(1, Ordering::AcqRel);
        }));

        loc.load(&*store.source(), "lang", "en-gb").unwrap();
        let snap_v1 = loc.snapshot();
        assert_eq!(loc.generation(), 1);
        assert_eq!(loc.get("greeting"), "Hello v1");
        assert_eq!(events.load(Ordering::Acquire), 1);

        // Corrupt file triggers watcher change; failed load preserves v1 and fires no listener.
        loose.write("lang/en-gb.hor", b"let broken =", 2);
        assert_eq!(watcher.poll_and_notify(&store, 1.0), 1);
        assert!(loc.load(&*store.source(), "lang", "en-gb").is_err());
        assert_eq!(loc.generation(), 1);
        assert_eq!(loc.get("greeting"), "Hello v1");
        assert_eq!(events.load(Ordering::Acquire), 1);

        // Valid v2 replaces active localization; old snapshot remains immutable v1.
        loose.write(
            "lang/en-gb.hor",
            br#"let strings = { greeting: "Hello v2" }"#,
            3,
        );
        assert_eq!(watcher.poll_and_notify(&store, 1.0), 1);
        loc.load(&*store.source(), "lang", "en-gb").unwrap();
        assert_eq!(loc.generation(), 2);
        assert_eq!(loc.get("greeting"), "Hello v2");
        assert_eq!(snap_v1.get("greeting"), "Hello v1");
        assert_eq!(events.load(Ordering::Acquire), 2);
    }

    #[test]
    #[cfg_attr(
        not(fighter2d),
        ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
    )]
    fn packaged_repo_assets_round_trip_through_memory_source() {
        let root = fighter_assets();
        let rel_paths = [
            "ui/localisation/en-gb.hor",
            "data/maps.hor",
            "backgrounds/player_select_bg.png",
        ];
        let mut entries = Vec::new();
        for rel in rel_paths {
            entries.push((rel, std::fs::read(root.join(rel)).unwrap()));
        }
        let expected: Vec<_> = entries.iter().map(|(p, b)| (*p, b.clone())).collect();
        let store = ContentStore::new(Arc::new(MemorySource::from_entries(entries).unwrap()));

        for (rel, bytes) in expected {
            assert_eq!(store.read_bytes(rel).unwrap(), bytes);
        }
    }

    #[test]
    #[cfg_attr(
        not(fighter2d),
        ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
    )]
    fn disk_overlay_lists_and_reads_other_language_without_replacing_active() {
        let loose = IsolatedDir::new("loc-overlay");
        loose.write(
            "ui/localisation/fr-fr.hor",
            br#"let strings = { common: { yes: "Oui" } }"#,
            1,
        );
        let overlay = OverlaySource::new(vec![
            Box::new(DiskSource::with_root(&loose.root)),
            Box::new(DiskSource::with_root(fighter_assets())),
        ])
        .unwrap();
        let store = ContentStore::new(Arc::new(overlay));

        let mut loc = Localization::new();
        loc.load(&*store.source(), "ui/localisation", "en-gb")
            .unwrap();
        let available = loc.languages(&*store.source());
        assert!(available.iter().any(|l| l == "en-gb"));
        assert!(available.iter().any(|l| l == "fr-fr"));

        assert_eq!(
            loc.in_language(&store, "fr-fr", "common.yes").as_deref(),
            Some("Oui")
        );
        // Active language catalog stays en-gb.
        assert_eq!(loc.language(), "en-gb");
    }

    #[test]
    #[cfg_attr(
        not(fighter2d),
        ignore = "needs the files of the Fighter2D game: set HORIZON_FIGHTER2D to its folder and build again"
    )]
    fn packaged_2d_assets_decode_in_memory_via_public_loaders() {
        use horizon::atlas::AsepriteFile;
        use horizon::audio::SoundCache;
        use horizon::content::ReadAll as _;
        use horizon::graphics::{BitmapFont, Filter, Image};
        use horizon::hidl;
        use horizon::tilemap::{TileMap, TileMapError};

        let engine_assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Horizon/Assets");
        let testing_assets =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../Horizon.Testing/Assets");
        let fighter = fighter_assets();

        let mut pkg = MemorySource::new();
        let entries = [
            (
                "Assets/fonts/vcr_mono/vcr_mono.fnt",
                engine_assets.join("fonts/vcr_mono/vcr_mono.fnt"),
            ),
            (
                "Assets/fonts/vcr_mono/vcr_mono.png",
                engine_assets.join("fonts/vcr_mono/vcr_mono.png"),
            ),
            (
                "Assets/global/loading.aseprite",
                engine_assets.join("global/loading.aseprite"),
            ),
            (
                "Assets/maps/town.tmx",
                testing_assets.join("examples/checks/tilemap/town.tmx"),
            ),
            (
                "Assets/maps/objects/light.tx",
                testing_assets.join("examples/checks/tilemap/objects/light.tx"),
            ),
            (
                "Assets/maps/slanted.tmx",
                testing_assets.join("examples/checks/tilemap/slanted.tmx"),
            ),
            (
                "Assets/maps/tiles.tsx",
                testing_assets.join("examples/checks/tilemap/tiles.tsx"),
            ),
            (
                "Assets/maps/tiles.png",
                testing_assets.join("examples/checks/tilemap/tiles.png"),
            ),
            (
                "Assets/maps/clouds.png",
                testing_assets.join("examples/checks/tilemap/clouds.png"),
            ),
            ("Assets/data/maps.hor", fighter.join("data/maps.hor")),
            (
                "Assets/ui/localisation/en-gb.hor",
                fighter.join("ui/localisation/en-gb.hor"),
            ),
            (
                "Assets/sounds/hits/block_0.ogg",
                fighter.join("sounds/hits/block_0.ogg"),
            ),
        ];
        for (virtual_path, disk_path) in entries {
            let bytes = std::fs::read(&disk_path)
                .unwrap_or_else(|e| panic!("missing packaged fixture {}: {e}", disk_path.display()));
            pkg.insert(virtual_path, bytes).unwrap();
        }
        let store = ContentStore::new(Arc::new(pkg));
        let src = store.source();

        // 1. Font atlas (.fnt + companion .png page, no disk fallback).
        let fnt_text = src.read_text("Assets/fonts/vcr_mono/vcr_mono.fnt").unwrap();
        let bm_font = BitmapFont::from_fnt_with_pages(&fnt_text, |page| {
            let bytes = src.read_bytes(&format!("Assets/fonts/vcr_mono/{page}"))?;
            Image::decode(&bytes, Filter::Nearest)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))
        })
        .unwrap();
        assert!(!bm_font.page_files().is_empty());
        assert!(bm_font.glyph('A').is_some());

        // 2. Image (.png) and Aseprite sprite (.aseprite).
        let tile_img =
            Image::decode(&src.read_bytes("Assets/maps/tiles.png").unwrap(), Filter::Nearest)
                .unwrap();
        assert!(tile_img.width() > 0 && tile_img.height() > 0);
        let ase = AsepriteFile::open_from_source(&*src, "Assets/global/loading.aseprite").unwrap();
        assert!(ase.width() > 0 && ase.height() > 0 && ase.frame_count() > 0);

        // 3. Tilemap (.tmx + .tsx + .png); isometric slanted.tmx must fail typed Unsupported.
        let town = TileMap::load_from_content(&*src, "Assets/maps/town.tmx").unwrap();
        assert!(!town.layers.is_empty() && town.image_paths().next().is_some());
        let slanted = TileMap::load_from_content(&*src, "Assets/maps/slanted.tmx");
        assert!(
            matches!(slanted, Err(TileMapError::Unsupported(_))),
            "expected typed Unsupported for isometric slanted.tmx, got {slanted:?}"
        );

        // 4. Authored data (.hor) + localization (.hor).
        let maps_text = src.read_text("Assets/data/maps.hor").unwrap();
        let (stmts, diags) = hidl::parse_all(&maps_text);
        assert!(diags.is_empty(), "unexpected HIDL diagnostics: {diags:?}");
        assert!(!stmts.is_empty());
        let mut loc = Localization::new();
        loc.load(&*src, "Assets/ui/localisation", "en-gb").unwrap();
        assert!(loc.count() > 0);

        // 5. Sound (.ogg) through SoundCache.
        let sound_cache = SoundCache::new();
        let sound = sound_cache
            .load_from_store(&store, "Assets/sounds/hits/block_0.ogg", None)
            .unwrap();
        assert!(sound.sample_rate() > 0 && sound.frames() > 0);

        // Note: C# `.slang` ShaderPreprocessor has no Rust public counterpart; Rust ships WGSL
        // validated statically via Naga (`scripts/verify.ps1 -Static`).
    }
}

//! 2D asset integration: images, fonts, sprite sheets, scenes and prefabs through the content
//! store, with asset lifetimes tied to scenes.
//!
//! * [`Assets2D`] loads and caches assets from a [`horizon_content::ContentStore`]. Keys come
//!   from the installed source, reloads of a path (see [`Assets2D::pump`]) drop what was made
//!   from it, and documents that `include` it.
//! * [`SceneAssets`] is one scene's scope (C# `Scene.Assets`). Everything a scene loads through
//!   it is freed, and its finalizers run, when the scene's world is dropped.
//! * [`Preload`] follows files that are still being fetched (a browser), including failures.
//! * [`SceneSpec`] and [`PrefabSpec`] parse `.scene.hor` / `.prefab.hor` and spawn into a
//!   [`horizon_scene::World`] through a [`Registry`] of component types ([`Registry::standard`]
//!   has the engine's own, under their C# names), and write a world back out with
//!   [`SceneSpec::capture`] / [`SceneSpec::to_document`].
//! * [`GameSceneCatalog`] is the project's `scenes.hor`; [`SpawnPoint2D`] marks where players
//!   start.
//!
//! Wiring, in a game:
//!
//! ```ignore
//! let store = Arc::new(ContentStore::new(Arc::new(DiskSource::with_root("Assets"))));
//! let assets = Assets2D::new(store);
//! engine.resources.insert(assets.clone());
//! // pick the scene (HORIZON_GAME_SCENE, or the first):
//! let catalog = assets.scene_catalog("")?;
//! let entry = catalog.try_resolve_requested(None, |k| std::env::var(k).ok())?;
//! let path = entry.and_then(|e| e.try_get_string("scene")).unwrap_or("level1.scene.hor");
//! // in the scene's init:
//! let mine = SceneAssets::ensure(ctx.world, &assets, "Level1");
//! let registry = Registry::standard();
//! let report = mine.load_scene(ctx.world, path, &registry)?;
//! let start = SpawnPoint2D::try_find(ctx.world, None, 0);
//! let hero = mine.sprite_sheet("hero.hor", Filter::Nearest)?;
//! // once per frame:
//! assets.pump(dt);
//! ```
//!
//! In a browser install a [`horizon_content::FetchSource`] instead and start a [`Preload`]
//! before the first scene reads anything.
mod authoring;
mod builtins;
mod catalog;
mod documents;
mod documents_v2;
pub(crate) mod layers;
mod names;
pub use documents_v2::{DocumentKind, DocumentV2};
pub(crate) use documents_v2::snake;
mod error;
pub mod fixtures;
#[cfg(feature = "gameplay")]
mod physics_fixtures;
mod preload;
pub(crate) mod props;
mod registry;
mod scope;
mod snapshot;
pub use snapshot::standard_snapshot_codecs;
mod serialize;
mod sheets;
mod spawn_point;
mod store;

pub use builtins::{
    ANIMATOR_2D, AUDIO_LISTENER, AUDIO_SOURCE, CAMERA_CONTROLLER, FontSource, PARTICLE_EMITTER,
    PHYSICS_BODY, SPAWN_POINT, SPRITE_ANIMATOR, RENDER_PIPELINE, SPRITE_RENDERER,
    SpriteSource, TEXT_2D, TILE_MAP,
};
pub(crate) use builtins::load_sprite_maps;
#[cfg(feature = "tools")]
pub(crate) use documents::set_pose;
#[cfg(any(feature = "tools", feature = "scripting"))]
pub use documents_v2::parse_fields;
pub use catalog::{CatalogError, GameSceneCatalog, GameSceneEntry};
pub use documents::{
    ComponentSpec, EntityLayer, EntityLoading, EntitySpec, Loading, PrefabOverrides, PrefabSpec, SceneSpec, SpawnReport,
    Transform3DSpec, TransformSpec,
};
pub use error::{AssetError, AssetKind};
pub use layers::{project_layers, project_tags};
pub use names::ComponentNames;
pub use preload::{LoadProgress, Preload};
pub use props::{PropertyInfo, PropertyKind};
pub(crate) use registry::Remembered;
#[cfg(feature = "scripting")]
pub(crate) use registry::{Part, group_of};
pub use registry::{
    ComponentInfo, ComponentType, Factory, Props, RawFields, RawUpdate, Registry, ResolveError,
    SpawnContext,
};
pub use scope::SceneAssets;
pub use serialize::Captured;
pub use sheets::{SpriteSheet2D, SpriteView};
pub use spawn_point::SpawnPoint2D;
#[cfg(feature = "gameplay")]
pub(crate) use store::hor_files;
pub use store::{Assets2D, MAX_ASSET_BYTES, MAX_STRIP_SIZE, ReleaseReport};

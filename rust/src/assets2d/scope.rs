use std::sync::Arc;

use horizon_content::AssetScope;
use horizon_graphics::{Filter, Font, Image};
use horizon_scene::{EntityId, World};

use super::documents::{PrefabOverrides, PrefabSpec, SceneSpec, SpawnReport};
use super::error::AssetError;
use super::registry::Registry;
use super::sheets::SpriteSheet2D;
use super::store::{Assets2D, ReleaseReport};

struct ScopeOwner {
    assets: Assets2D,
    scope: AssetScope,
}

impl Drop for ScopeOwner {
    /// A scene that is dropped without being told to release still gives its assets back.
    fn drop(&mut self) {
        self.assets.release_scope(&self.scope);
    }
}

/// The assets one scene loaded: the Rust counterpart of C# `Scene.Assets`.
///
/// Everything loaded through it belongs to the scene's [`AssetScope`]. Dropping the last clone
/// (which happens when the scene's world is dropped, since [`SceneAssets::install`] keeps one
/// there), or calling [`SceneAssets::release`], frees what no other scene uses and runs the
/// finalizers added with [`SceneAssets::on_release`]. Clones share one scope.
#[derive(Clone)]
pub struct SceneAssets {
    owner: Arc<ScopeOwner>,
}

impl SceneAssets {
    pub fn new(assets: &Assets2D, name: impl Into<String>) -> Self {
        Self {
            owner: Arc::new(ScopeOwner {
                assets: assets.clone(),
                scope: AssetScope::new(name),
            }),
        }
    }

    /// Makes the scene's assets and keeps them in `world.resources`, so the world's lifetime is
    /// the scene's. Replaces (and so releases, once nothing else holds it) any earlier ones.
    pub fn install(world: &mut World, assets: &Assets2D, name: impl Into<String>) -> Self {
        let scene_assets = Self::new(assets, name);
        world.resources.insert(scene_assets.clone());
        scene_assets
    }

    /// The assets installed in `world`, or new ones named `name` when it has none or they were
    /// already released. For a scene's `init`, which may run again on a world that kept its
    /// resources.
    pub fn ensure(world: &mut World, assets: &Assets2D, name: impl Into<String>) -> Self {
        let existing = Self::of(world).filter(|e| !e.is_released()).cloned();
        existing.unwrap_or_else(|| Self::install(world, assets, name))
    }

    /// The assets [`SceneAssets::install`] put in `world`.
    pub fn of(world: &World) -> Option<&Self> {
        world.resources.get::<Self>()
    }

    pub fn assets(&self) -> &Assets2D {
        &self.owner.assets
    }

    pub fn scope(&self) -> &AssetScope {
        &self.owner.scope
    }

    pub fn name(&self) -> &str {
        self.owner.scope.name()
    }

    pub fn is_released(&self) -> bool {
        self.owner.scope.is_released()
    }

    /// Runs `finalizer` when the scene's assets are released (newest first). For what a cache
    /// entry's drop does not free: a registered listener, a handle, a GPU-side object.
    pub fn on_release(&self, finalizer: impl FnOnce() + Send + 'static) {
        self.owner.scope.on_release(finalizer);
    }

    /// Releases now instead of at drop. Later loads through this handle fail with
    /// [`AssetError::Released`]. Safe to call twice.
    pub fn release(&self) -> ReleaseReport {
        self.owner.assets.release_scope(&self.owner.scope)
    }

    fn scope_ref(&self) -> Option<&AssetScope> {
        Some(&self.owner.scope)
    }

    pub fn image(&self, path: &str, filter: Filter) -> Result<Image, AssetError> {
        self.owner.assets.image(path, filter, self.scope_ref())
    }

    /// See [`Assets2D::sound`].
    #[cfg(feature = "audio")]
    pub fn sound(&self, path: &str) -> Result<horizon_audio::Sound, AssetError> {
        self.owner.assets.sound(path, self.scope_ref())
    }

    /// See [`Assets2D::pbr_surface`].
    pub fn pbr_surface(
        &self,
        path: &str,
        part: &str,
        picture: &Image,
        maps: [&str; 3],
    ) -> Result<Option<Image>, AssetError> {
        self.owner
            .assets
            .pbr_surface(path, part, picture, maps, self.scope_ref())
    }

    pub fn float_image(&self, path: &str) -> Result<Arc<horizon_graphics::FloatImage>, AssetError> {
        self.owner.assets.float_image(path, self.scope_ref())
    }

    pub fn font(&self, path: &str) -> Result<Font, AssetError> {
        self.owner.assets.font(path, self.scope_ref())
    }

    pub fn aseprite_strip(&self, path: &str, layer: Option<&str>) -> Result<Image, AssetError> {
        self.owner
            .assets
            .aseprite_strip(path, layer, self.scope_ref())
    }

    pub fn sprite_sheet(&self, path: &str, filter: Filter) -> Result<SpriteSheet2D, AssetError> {
        self.owner
            .assets
            .sprite_sheet(path, filter, self.scope_ref())
    }

    pub fn scene_spec(&self, path: &str) -> Result<Arc<SceneSpec>, AssetError> {
        self.owner.assets.scene_spec(path, self.scope_ref())
    }

    /// A scene out of `text`, with its prefabs looked for as from the scene at `path`.
    #[cfg(feature = "tools")]
    pub(crate) fn scene_from_text(&self, path: &str, text: &str) -> Result<SceneSpec, AssetError> {
        self.owner.assets.scene_from_text(path, text)
    }

    /// See [`Assets2D::layout`].
    pub fn layout(&self, path: &str) -> Result<Arc<horizon_ui::layout_script::LayoutDocument>, String> {
        self.owner.assets.layout(path, self.scope_ref())
    }

    pub fn prefab_spec(&self, path: &str) -> Result<Arc<PrefabSpec>, AssetError> {
        self.owner.assets.prefab_spec(path, self.scope_ref())
    }

    pub fn text(&self, path: &str) -> Result<String, AssetError> {
        if self.is_released() {
            return Err(AssetError::Released {
                scope: self.name().into(),
            });
        }
        self.owner.assets.text(path)
    }

    /// Loads the `.scene.hor` at `path` into this scope and spawns it into `world`: its
    /// entities at the top of the world, `AssetPath` and `FontPath` properties loading through
    /// this scope (so they are freed with the scene). Problems with single entities and
    /// components come back in the [`SpawnReport`]; the file itself failing is the `Err`.
    pub fn load_scene(
        &self,
        world: &mut World,
        path: &str,
        registry: &Registry,
    ) -> Result<SpawnReport, AssetError> {
        self.load_scene_under(world, None, path, registry)
    }

    /// [`load_scene`](Self::load_scene) with the entities put under `parent`.
    pub fn load_scene_under(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        path: &str,
        registry: &Registry,
    ) -> Result<SpawnReport, AssetError> {
        let spec = self.scene_spec(path)?;
        Ok(spec.apply_under(world, parent, registry, Some(self)))
    }

    /// Loads the `.prefab.hor` at `path` into this scope and spawns a copy under `parent` (or as
    /// a root) with `overrides` applied to its root.
    pub fn instantiate_prefab(
        &self,
        world: &mut World,
        parent: Option<EntityId>,
        path: &str,
        registry: &Registry,
        overrides: &PrefabOverrides,
    ) -> Result<(EntityId, SpawnReport), AssetError> {
        let spec = self.prefab_spec(path)?;
        Ok(spec.instantiate_with(world, parent, registry, overrides, Some(self)))
    }
}

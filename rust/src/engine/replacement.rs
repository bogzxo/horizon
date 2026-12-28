use super::*;
use crate::{
    assets2d::{GameSceneCatalog, PrefabOverrides, Registry, SceneAssets},
    scene2d::{Scene2D, Scene2DApp, Scene2DContext},
};

struct AssetScene {
    path: String,
    registry: Registry,
    prefab: Option<PrefabOverrides>,
    reload: bool,
}
impl Scene2DApp for AssetScene {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        let Some(assets) = SceneAssets::of(ctx.world).cloned() else {
            ctx.commands
                .reject_preparation("the scene requires Assets2D in the engine resources");
            return;
        };
        if self.reload {
            assets.assets().invalidate(&self.path);
        }
        let result = match &self.prefab {
            Some(overrides) => assets
                .instantiate_prefab(ctx.world, None, &self.path, &self.registry, overrides)
                .map(|(_, report)| report),
            None => assets.load_scene(ctx.world, &self.path, &self.registry),
        };
        match result {
            Ok(report) if report.is_clean() => {}
            Ok(report) => ctx
                .commands
                .reject_preparation(format!("{}: {report:?}", self.path)),
            Err(error) => ctx.commands.reject_preparation(error.to_string()),
        }
    }
}

impl GameEngine {
    /// Stage an authored scene or prefab in a fresh world. Reload bypasses the cached
    /// document without broadcasting a reload to the live scene before acceptance.
    pub fn replace_asset_scene(
        &mut self,
        path: impl Into<String>,
        registry: Registry,
        prefab: Option<PrefabOverrides>,
        reload: bool,
        rejected: impl FnOnce(String) + 'static,
    ) {
        let app = AssetScene {
            path: path.into(),
            registry,
            prefab,
            reload,
        };
        self.scenes
            .commands
            .set_scene_safely(Scene2D::new(app, &self.config), rejected);
    }
    pub fn replace_catalog_scene(
        &mut self,
        catalog: &GameSceneCatalog,
        id: &str,
        registry: Registry,
        reload: bool,
        rejected: impl FnOnce(String) + 'static,
    ) {
        let Some(entry) = catalog.find(id) else {
            return rejected(format!("unknown scene {id}"));
        };
        if let Some(path) = entry
            .try_get_string("scene")
            .filter(|p| !p.trim().is_empty())
        {
            self.replace_asset_scene(path, registry, None, reload, rejected);
        } else if let Some(path) = entry
            .try_get_string("prefab")
            .filter(|p| !p.trim().is_empty())
        {
            self.replace_asset_scene(path, registry, Some(Default::default()), reload, rejected);
        } else {
            rejected(format!("scene {id} has no scene or prefab path"));
        }
    }
}

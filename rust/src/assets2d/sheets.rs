use std::sync::Arc;

use glam::Vec2;
use horizon_atlas::{SpriteDefinition, SpriteSheetDefinition};
use horizon_content::AssetScope;
use horizon_core::{Color, Rect};
use horizon_graphics::{Canvas, Filter, Image};

use super::error::AssetError;
use super::store::{Assets2D, is_aseprite};

/// A loaded sprite sheet definition that hands out sprites with their images.
///
/// Images are loaded on first use through the same caches and scope as the definition, so a
/// scene that asked for the sheet owns exactly the images it drew from. Cheap to clone.
#[derive(Clone)]
pub struct SpriteSheet2D {
    assets: Assets2D,
    scope: Option<AssetScope>,
    definition: Arc<SpriteSheetDefinition>,
    filter: Filter,
}

impl SpriteSheet2D {
    pub(crate) fn new(
        assets: Assets2D,
        scope: Option<AssetScope>,
        definition: Arc<SpriteSheetDefinition>,
        filter: Filter,
    ) -> Self {
        Self {
            assets,
            scope,
            definition,
            filter,
        }
    }

    pub fn definition(&self) -> &SpriteSheetDefinition {
        &self.definition
    }

    /// The sprite names, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.definition.sprites.keys().map(String::as_str)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.definition.get(name).is_some()
    }

    /// Resolves `name` (`name`, `name@theme`, `name#frame`) and loads its image. `Ok(None)` for
    /// a name the sheet does not have; `Err` when the image could not be loaded (and
    /// [`AssetError::is_pending`] says whether it is still arriving).
    pub fn sprite(
        &self,
        name: &str,
        theme: Option<&str>,
    ) -> Result<Option<SpriteView>, AssetError> {
        let Some(definition) = self.definition.resolve(name, theme) else {
            return Ok(None);
        };
        let scope = self.scope.as_ref();
        let image = if is_aseprite(&definition.image_path) {
            self.assets.aseprite_strip(
                &definition.image_path,
                definition.layer.as_deref(),
                scope,
            )?
        } else {
            self.assets
                .image(&definition.image_path, self.filter, scope)?
        };
        Ok(Some(SpriteView { definition, image }))
    }

    /// Loads the image of every sprite now, so a loading screen finds failures before the first
    /// frame that draws them. Returns how many distinct images the sheet needs.
    pub fn load_all(&self) -> Result<usize, AssetError> {
        let mut loaded = std::collections::HashSet::new();
        for name in self.definition.sprites.keys() {
            if let Some(view) = self.sprite(name, None)? {
                loaded.insert((
                    view.definition.image_path.clone(),
                    view.definition.layer.clone(),
                ));
            }
        }
        Ok(loaded.len())
    }
}

/// One resolved sprite: where its frames are in its image.
#[derive(Clone)]
pub struct SpriteView {
    pub definition: SpriteDefinition,
    pub image: Image,
}

impl SpriteView {
    pub fn frame_count(&self) -> u32 {
        self.definition.frames.max(1)
    }

    /// Seconds each frame shows (the sheet's, or 0.1 when it gives none).
    pub fn frame_seconds(&self) -> f32 {
        self.definition.animation_definition().frame_time_seconds
    }

    /// One frame's size in pixels.
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.definition.width as f32, self.definition.height as f32)
    }

    /// Where `frame` is in the image, in pixels. A frame past the last wraps around.
    pub fn frame_rect(&self, frame: u32) -> Rect {
        let (x, y) = self.definition.frame_at(frame % self.frame_count());
        Rect::new(
            x as f32,
            y as f32,
            self.definition.width as f32,
            self.definition.height as f32,
        )
    }

    /// Draws `frame` into `destination`.
    pub fn draw(&self, canvas: &mut Canvas, frame: u32, destination: Rect, tint: Color) {
        canvas.sprite(&self.image, self.frame_rect(frame), destination, tint);
    }
}

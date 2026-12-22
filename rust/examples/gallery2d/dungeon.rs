//! Run the standalone dungeon in its own scene layer, with an isolated physics world.
#[path = "../gameplay2d/assets.rs"]
mod assets;
#[path = "../gameplay2d/game.rs"]
mod game;
#[path = "../gameplay2d/hud.rs"]
mod hud;
#[path = "../gameplay2d/scene.rs"]
mod scene;
use super::GalleryScene;
use horizon::prelude::*;
pub struct DungeonEntry {
    game: Option<game::Dungeon>,
    returned: bool,
}
impl DungeonEntry {
    pub fn new() -> Result<Self, String> {
        let mut game = game::Dungeon::new()?;
        game.embedded = true;
        Ok(Self {
            game: Some(game),
            returned: false,
        })
    }
}
impl GalleryScene for DungeonEntry {
    fn update(&mut self, c: &mut Scene2DContext<'_>, _: f32, _: bool) {
        if let Some(game) = self.game.take() {
            let mut config = EngineConfig::new("Dungeon", 1600, 900);
            config.physics_hz = 120;
            c.commands
                .push(Scene2D::new(game, &config), SceneBelow::Suspended);
        } else {
            self.returned = true;
        }
    }
    fn return_to_menu(&self) -> bool {
        self.returned
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let _ = f.ui_canvas.text(
            &Font::ui(),
            "Down in the dark",
            vec2(30., 90.),
            24.,
            Color::WHITE,
        );
    }
}

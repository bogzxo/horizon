//! A published game in a browser. Its page has `game.hpak` beside it, with the documents and scripts, and the cooked meshes
//! and textures of a 3D game in a folder, from which it fetches what the picture needs. `web/game.html` is the page.

#[cfg(target_arch = "wasm32")]
#[path = "horizon_player/game.rs"]
mod game;

#[cfg(target_arch = "wasm32")]
mod page {
    use std::error::Error;

    use horizon::GameEngine;
    use horizon::assets3d::CookService;
    use horizon::content::{FetchLimits, FetchSource, ReadAll};
    use horizon::core::threading::WorkScheduler;
    use horizon::gameplay::Pack;
    use horizon::scene3d::{Meshes3D, StartWithRenderer3D};
    use wasm_bindgen::prelude::*;

    use super::game::{Files, Game};

    const PACK: &str = "game.hpak";
    /// The canvas in `web/game.html`.
    const CANVAS: &str = "horizon-canvas";
    /// The largest pack a page takes. It is in memory whole while it is read.
    const MOST_BYTES: usize = 256 << 20;

    /// Loads the game and starts it. Fails with a sentence for the player.
    #[wasm_bindgen]
    pub async fn start() -> Result<(), JsValue> {
        play().await.map_err(|error| js_sys::Error::new(&error.to_string()).into())
    }

    async fn play() -> Result<(), Box<dyn Error>> {
        let pack = {
            let fetch = FetchSource::new("").with_limits(FetchLimits { max_file_bytes: MOST_BYTES, ..Default::default() });
            fetch.fetch(PACK).await?;
            Pack::from_bytes(&fetch.source().read_bytes(PACK)?)?
        };
        let mut game = Game::read(Files::of_pack(&pack, None, false)?)?;
        // Without its name the engine puts a canvas of its own below the page's, and the keys go to the wrong one.
        game.config.window.canvas_id = Some(CANVAS.into());
        if let Some(scripts) = &game.scripts {
            scripts.borrow_mut().go_on_after_faults();
        }
        let mut engine = GameEngine::new(game.config.clone());
        if let Some(folder) = pack.cooked_beside() {
            let service = CookService::of_page(folder, WorkScheduler::new(4)).await?;
            engine.resources.insert(Meshes3D::new(service));
        }
        engine.resources.insert(StartWithRenderer3D::default());
        #[cfg(feature = "audio")]
        {
            use horizon::sound::{AudioConfig, GameEngineAudioExt};
            engine.install_audio(AudioConfig::auto());
        }
        let (scene, _) = game.begin(true);
        Ok(engine.run(scene)?)
    }
}

/// In a browser the page calls `start`.
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("horizon-page runs only in a browser, build it for wasm32-unknown-unknown");
}

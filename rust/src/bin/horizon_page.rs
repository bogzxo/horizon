//! A published game in a browser. Its page has `game.hpak` beside it, with the documents and scripts, and the cooked meshes
//! and textures of a 3D game in a folder, from which it fetches what the picture needs. `web/game.html` is the page.

#[cfg(target_arch = "wasm32")]
#[path = "horizon_player/game.rs"]
mod game;

// The game knows whoever keeps its input. A browser has no file for it, so nobody does here.
#[cfg(target_arch = "wasm32")]
#[allow(dead_code)]
#[path = "horizon_player/kept_inputs.rs"]
mod kept_inputs;

#[cfg(target_arch = "wasm32")]
mod page {
    use std::cell::OnceCell;
    use std::error::Error;
    use std::rc::Rc;

    use horizon::GameEngine;
    use horizon::assets3d::CookService;
    use horizon::content::{FetchLimits, FetchSource, ReadAll};
    use horizon::core::threading::WorkScheduler;
    use horizon::gameplay::Pack;
    use horizon::scene3d::{Meshes3D, StartWithRenderer3D};
    use wasm_bindgen::prelude::*;

    use super::game::{self, Files, Game, Progress};

    const PACK: &str = "game.hpak";
    /// The canvas in `web/game.html`.
    const CANVAS: &str = "horizon-canvas";
    /// The largest pack a page takes. It is in memory whole while it is read.
    const MOST_BYTES: usize = 256 << 20;

    thread_local!(static GAME: OnceCell<Progress> = const { OnceCell::new() });

    /// Whether the game has ended, which the page asks now and then, or its last picture would just stand there. Nothing
    /// while it goes on, an empty text when it ended by itself, and otherwise why it had to stop.
    #[wasm_bindgen]
    pub fn ended() -> Option<String> {
        GAME.with(|game| {
            let result = &game.get()?.result;
            let why = result.borrow().as_ref().err().cloned();
            // The scene of the game has the other half, and is gone when the engine has ended.
            why.or_else(|| (Rc::strong_count(result) == 1).then(String::new))
        })
    }

    /// Ends the game, for a page that goes on to something else.
    #[wasm_bindgen]
    pub fn leave() {
        GAME.with(|game| _ = game.get().map(|game| game.leave.set(true)));
    }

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
        let mut files = Files::of_pack(&pack, None, false)?;
        files.keep_saves();
        let mut game = Game::read(files)?;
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
        game::take_loading_screen(&mut engine, &game.assets);
        #[cfg(feature = "audio")]
        {
            use horizon::sound::{AudioConfig, GameEngineAudioExt};
            engine.install_audio(AudioConfig::auto());
        }
        let (scene, progress) = game.begin(true, true);
        GAME.with(|game| _ = game.set(progress));
        Ok(engine.run(scene)?)
    }
}

/// In a browser the page calls `start`.
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    eprintln!("horizon-page only runs in a browser. Build it for wasm32-unknown-unknown");
}

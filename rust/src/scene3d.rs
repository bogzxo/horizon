//! From the simulation's world to the renderer's [`RenderWorld3D`](crate::render3d::RenderWorld3D), and to
//! the canvas.
//!
//! The simulation owns an [`Extractor3D`] for each world. It hands out [`WorldFrame3D`]s, which carry no
//! reference into the world, and the render thread draws them with a [`SceneRenderer3D`]. An engine does all
//! of this by itself for a scene whose world has an active `Camera3D`, as long as a [`Meshes3D`] is among
//! its resources. [`Pipeline3D`] among them says how.
//!
//! # What is guaranteed
//!
//! - An instance keeps its place while its component lives, and `moved` names every place whose content
//!   differs from the frame before.
//! - `prev_world` and `View3D::previous` are of the last frame that was drawn, not of the last tick.
//! - A frame allocates nothing once the scene has settled.

mod cuts;
mod extract;
mod held;
mod link;
mod materials;
mod meshes;
mod painted;
#[cfg(not(target_arch = "wasm32"))]
mod pack;
#[cfg(not(target_arch = "wasm32"))]
mod shine;
mod ring;
mod roofs;
mod textures;
mod uses;
#[cfg(test)]
mod tests;
#[cfg(all(target_os = "macos", feature = "window-test"))]
#[doc(hidden)]
pub mod window_test;

pub use extract::{Detail3D, Extractor3D, ViewRequest3D, instance_of};
pub use link::{SceneRenderer3D, WorldFrame3D};
pub(crate) use link::{Making3D, STANDS_STILL};
#[cfg(not(target_arch = "wasm32"))]
pub use pack::{CookedGame, cook_game};
#[cfg(not(target_arch = "wasm32"))]
pub use shine::{FinishedLight, LightProgress, finish_light};
pub use materials::material_of;
pub use meshes::{MeshLibrary3D, MeshState3D, Meshes3D, ReadyMesh3D};

use crate::components3d::{ByHand3D, Quality3D};
use crate::render3d::{DebugView, GpuLayer, Settings3D};

/// The layer an engine draws its 3D scene into.
pub const GAME_LAYER: GpuLayer = GpuLayer(0);

/// Lets a program with a window start a 3D scene without standing still while the renderer is made, which can take
/// seconds. Put it among `GameEngine::resources`: the engine then holds the game at its first moment and shows that
/// it is loading, until the renderer has drawn the scene with all its meshes and textures, and takes this away again.
///
/// Not for an engine without a window, where nothing is ever drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StartWithRenderer3D {
    /// For how many seconds the game was held so far.
    pub(crate) held: f32,
    /// For how many of them there was a picture that lacked something although nothing was being loaded any more.
    unfinished: f32,
    /// How many meshes and textures were still to come, and for how many seconds none of them has.
    left: (usize, usize),
    stuck: f32,
    /// The most meshes and textures there were to come at once, and whether the renderer has drawn anything yet.
    most: (usize, usize),
    drawn: bool,
    /// Whether models are cooked, which a large one takes minutes for. They are only read when they were cooked before.
    cooks: bool,
    /// The most pages of geometry the renderer has held.
    pages: u32,
    /// How many models workers still make collision shapes of, once they were asked.
    pub(crate) shapes: Option<usize>,
    /// How much of the work on the models is done, and on models and textures together, from 0 to 1. Neither goes back when a
    /// script asks for more.
    models: f32,
    share: f32,
    /// After how many seconds the first step of the game was made, behind the cover.
    pub(crate) begun: Option<f32>,
}

impl StartWithRenderer3D {
    /// After this many seconds in which nothing more was loaded the game goes on without a picture. A computer that
    /// can't draw 3D would otherwise never start it.
    pub(crate) const LONGEST: f32 = 60.0;
    /// The same while the renderer draws and a worker is still busy with a model or texture. Cooking a large tree for the first
    /// time takes minutes, and the game would start without it.
    pub(crate) const LONGEST_AT_WORK: f32 = 900.0;
    /// So long a picture that lacks something stays hidden once every mesh and texture is loaded, counted from the last
    /// page of geometry that arrived. It is the last way out: for geometry that can't come the renderer stops waiting much sooner, see
    /// `Patience` in `scene3d/link.rs`.
    const LONGEST_UNFINISHED: f32 = 10.0;

    /// Whether the game goes on waiting, `elapsed` seconds after it was asked the last time. `left` is how many meshes
    /// and textures are still to come, `pages` how many pages of geometry the renderer holds, and `works` whether a worker is
    /// busy with one of them.
    pub(crate) fn waits(
        &mut self,
        drawn: bool,
        left: (usize, usize),
        pages: u32,
        whole: bool,
        works: bool,
        elapsed: f32,
    ) -> bool {
        /// Reading a cooked model doesn't take as long as this.
        const COOKED_BY_THEN: f32 = 4.0;
        self.held += elapsed;
        self.drawn = drawn;
        self.most = (self.most.0.max(left.0), self.most.1.max(left.1));
        // Only more pages than ever count. In a memory that is too small one page drives out another for ever.
        if left != self.left || pages > self.pages {
            (self.stuck, self.unfinished) = (0.0, 0.0);
            (self.left, self.pages) = (left, self.pages.max(pages));
            return !(drawn && whole);
        }
        self.stuck += elapsed;
        // In a browser a worker only waits for a file.
        self.cooks |= !cfg!(target_arch = "wasm32") && works && left.0 > 0 && self.stuck > COOKED_BY_THEN;
        // On a slow or busy computer loading alone takes longer than that, and half a street is worse than a wait.
        if drawn && left == (0, 0) {
            self.unfinished += elapsed;
        }
        let longest = if drawn && works && left != (0, 0) { Self::LONGEST_AT_WORK } else { Self::LONGEST };
        !(drawn && whole) && self.unfinished <= Self::LONGEST_UNFINISHED && self.stuck <= longest
    }

    /// The first step of the game was made. It may have put the camera somewhere else, so the wait for a whole picture has its time once
    /// more.
    pub(crate) fn begins(&mut self) {
        self.begun = Some(self.held);
        (self.stuck, self.unfinished, self.pages) = (0.0, 0.0, 0);
    }

    /// So many of the seconds that [`waits`](Self::waits) hears of next don't count for a picture that lacks something. All of them if
    /// that is only the light of the probes, for which the renderer has a limit of its own that is longer while not even those around
    /// the camera have any. And most of a frame that a busy graphics card took ten seconds for, in which nothing could come.
    pub(crate) fn forgives(&mut self, seconds: f32) {
        self.unfinished -= seconds;
    }

    /// Tells it how much work the models are that aren't there yet, and all of them.
    pub(crate) fn has_left(&mut self, [left, all]: [f32; 2]) {
        let done = |left: f32, all: f32| if all > 0.0 { 1.0 - left / all } else { 0.0 };
        self.models = self.models.max(done(left, all));
        self.share = self.share.max(done(left + self.left.1 as f32, all + self.most.1 as f32));
    }

    /// What the bar shows. Something moves over it all the same, as a large model can take seconds for a percent and nobody knows
    /// how long a GPU driver takes for its shaders.
    pub(crate) fn progress(&self) -> crate::loading::ScreenProgress {
        crate::loading::ScreenProgress { fraction: self.share, indeterminate: true }
    }

    /// What is waited for, for somebody who has looked at the bar for a while. `compiled` is how many pipelines are done, or 0 if
    /// that isn't known. How many there will be nobody knows, as each part of the renderer makes its own when it is needed.
    pub(crate) fn says(&self, compiled: u32) -> Option<String> {
        /// Before this many seconds a text would only flash.
        const WORTH_A_WORD: f32 = 1.5;
        let ((meshes, textures), most) = (self.left, self.most.1);
        // A few large models can be most of the work, so counting them would stand still for minutes.
        let models = (self.models * 100.0) as u32;
        (self.held > WORTH_A_WORD).then(|| {
            if meshes > 0 && models == 100 {
                "Preparing the shapes for collisions".into()
            } else if meshes > 0 && self.cooks {
                format!("Preparing models, {models} %. The first start takes the longest.")
            } else if meshes > 0 {
                format!("Loading models, {models} %")
            } else if textures > 0 {
                format!("Loading textures, {} of {most}", most - textures)
            } else if !self.drawn {
                let done = if compiled > 0 { format!(", {compiled} done") } else { String::new() };
                format!("Compiling shaders{done}. This happens once and can take up to a minute.")
            } else {
                "Almost there".into()
            }
        })
    }
}

/// A camera of somebody who looks at a game from outside. While it is among `GameEngine::resources`, a 3D scene is seen from there and
/// not from its own camera, which nothing in the game notices. A scene without a camera can be seen that way too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookFrom3D(pub crate::render3d::Camera);

/// How an engine draws its 3D scenes. Among `GameEngine::resources`, and the default without it.
///
/// The host also fills a [`Stats3D`](crate::render3d::Stats3D) that is among them after every frame, so a scene can
/// show what the renderer did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pipeline3D {
    /// For a scene for which nobody has chosen a quality. While there is no `Pipeline3D`, the graphics card decides, see
    /// [`Quality3D::for_card`](crate::components3d::Quality3D::for_card).
    pub settings: Settings3D,
    /// What the player has chosen, as in a menu. It goes before the quality of the scene, and a script's
    /// `pipeline3d.set_preset` before it. It can change at any time, and the next frame follows.
    pub quality: Quality3D,
    /// Single values that the player has set beside it.
    pub by_hand: ByHand3D,
    pub debug: DebugView,
    /// Meshes stay culled for the camera of the frame before, while the image goes on with that of the scene.
    pub freeze_culling: bool,
    /// Counts what culling leaves out and why, see [`Stats3D::left_out`](crate::render3d::Stats3D::left_out). A frame then takes a
    /// little longer.
    pub count_culling: bool,
    /// Lightning swells and fades softly instead of flashing. Quick flashes can harm people with epilepsy, so a game should let the
    /// player choose it. It is soft too when a script says so with `pipeline3d.soft_flashes`.
    pub soft_flashes: bool,
    /// Measures the GPU time of every step, see [`Stats3D::gpu_ms`](crate::render3d::Stats3D::gpu_ms). A frame then
    /// takes a little longer.
    pub time_steps: bool,
}

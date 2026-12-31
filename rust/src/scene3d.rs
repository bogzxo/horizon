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
mod looks;
mod materials;
mod meshes;
mod painted;
#[cfg(not(target_arch = "wasm32"))]
mod ahead;
#[cfg(not(target_arch = "wasm32"))]
mod pack;
#[cfg(not(target_arch = "wasm32"))]
mod shine;
mod ring;
mod roofs;
mod textures;
#[cfg(not(target_arch = "wasm32"))]
pub mod streaming;
mod uses;
#[cfg(test)]
mod tests;
#[cfg(all(target_os = "macos", feature = "window-test"))]
#[doc(hidden)]
pub mod window_test;

pub(crate) use extract::Faces;
pub use extract::{Detail3D, Extractor3D, HairFault, HairStyles3D, ViewRequest3D, instance_of};
pub use link::{Scenes3D, SceneRenderer3D, WorldFrame3D};
#[cfg(test)]
pub(crate) use link::FakeRenderer;
pub(crate) use link::{Making3D, STANDS_STILL};
pub use looks::provide_scene_looks;
#[cfg(feature = "scripting")]
pub(crate) use looks::{SceneLooks, provide_project_looks, provide_referenced_looks, read_environment_preset};
#[cfg(not(target_arch = "wasm32"))]
pub use ahead::wanted_ahead;
#[cfg(not(target_arch = "wasm32"))]
pub use pack::{CookedGame, cook_game};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use streaming::landscape::parts_of_prefab;
#[cfg(not(target_arch = "wasm32"))]
pub use shine::{FinishedLight, LightProgress, finish_light};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use materials::block_look;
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
    /// Whether models are cooked, which a large one takes minutes for. They are only read when they were cooked before.
    cooks: bool,
    /// The most pages of geometry the renderer has held.
    pages: u32,
    /// How many models workers still make collision shapes of, once they were asked.
    pub(crate) shapes: Option<usize>,
    /// How many surface growths or plant fields are still waiting or computing.
    pub(crate) growth: usize,
    /// Whether a worker thread is actively computing growth or plants.
    pub(crate) growth_works: bool,
    /// After how many seconds the first step of the game was made, behind the cover.
    pub(crate) begun: Option<f32>,
    /// What the loading screen shows, from the first frame on.
    pub(crate) progress: Option<Box<crate::loading::progress::Progress>>,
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

    /// Whether models are cooked and not only read, which takes minutes for a large one.
    pub(crate) fn cooks(&self) -> bool {
        self.cooks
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

//! HIDL v1 gameplay on a Horizon [`World`](horizon_scene::World): `component` and `behaviour`
//! declarations bound to the entities of `.scene.hor` / `.prefab.hor` documents, ticked
//! deterministically, hot-reloadable, and rewindable together with the world.

mod begin_from;
mod binding;
mod convert;
mod digest;
mod host;
mod input;
mod native;
#[cfg(feature = "nanite")]
mod physics3d;
#[cfg(feature = "nanite")]
mod pipeline3d;
mod plane2d;
mod project;
mod replay;
mod ring;
mod uses;
mod view3d;

pub use begin_from::begin_from;
pub use binding::{ScriptBinding, register_script_types};
pub(crate) use binding::register_snapshot_codecs;
pub use host::{
    GameplayError, GameplayHost, PRELUDE_PATH, ReloadReport, Reloaded, SavedState, SceneChange, ScriptFault, ScriptSource, SoundBus,
    Again, Answered, Change, Place, Question, SoundRequest, Stood, Write, TestEnd, TickInput, Went, save_file, scene_problems,
};
pub use input::{InputBinder, parse_manifest_actions};
pub use native::{
    NativeBuild, NativeFunction, ScriptTier, build_native_image, build_native_image_for, native_entry,
    native_image,
};
#[cfg(feature = "nanite")]
pub use physics3d::set_scene_gravity;
#[cfg(feature = "nanite")]
pub use pipeline3d::{Pipeline3D, Preset3D};
#[cfg(feature = "nanite")]
pub use project::{DirFiles, META, Pack, PackSource, ProjectFiles, ScriptProject};
pub use replay::{
    Counterfactual, FieldOverride, PoseWriter, ReplayChange, TRAIL_LIMIT, TrailPose,
};
pub use crate::hidl::uses::{ScriptUses, Spot};
pub use uses::script_uses;
pub use ring::{HeatLine, HistoryPace, TimeTravelStatus};

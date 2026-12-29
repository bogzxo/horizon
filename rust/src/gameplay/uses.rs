//! What the scripts of a running game name in a scene.

use super::{ScriptSource, ScriptUses};
use crate::assets2d::{SceneAssets, SceneSpec};

/// What these scripts, and the layouts that `scene` shows, name in it. Without `assets` it is only the scripts.
pub fn script_uses(sources: &[ScriptSource], scene: &SceneSpec, assets: Option<&SceneAssets>) -> ScriptUses {
    let scripts = sources.iter().map(|source| (&*source.path, &*source.text));
    ScriptUses::with_layouts(scripts, scene.layouts(), |path| assets?.text(path).ok())
}

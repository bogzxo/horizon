//! What the scripts of a running game name in a scene.

use super::{ScriptSource, ScriptUses};
use crate::assets2d::{EntitySpec, SceneAssets, SceneSpec};
use crate::hidl::Value;

/// What these scripts, and the layouts that `scene` shows, name in it. Without `assets` it is only the scripts.
pub fn script_uses(sources: &[ScriptSource], scene: &SceneSpec, assets: Option<&SceneAssets>) -> ScriptUses {
    let mut shown = Vec::new();
    scene.entities.iter().for_each(|entity| layouts_of(entity, &mut shown));
    let scripts = sources.iter().map(|source| (&*source.path, &*source.text));
    ScriptUses::with_layouts(scripts, shown, |path| assets?.text(path).ok())
}

fn layouts_of(entity: &EntitySpec, shown: &mut Vec<String>) {
    let fields = entity.components.iter().flat_map(|component| &component.properties);
    shown.extend(fields.filter_map(|(_, value)| match value {
        Value::String(text) if text.ends_with(".layout.hor") => Some(text.to_string()),
        _ => None,
    }));
    entity.children.iter().for_each(|child| layouts_of(child, shown));
}

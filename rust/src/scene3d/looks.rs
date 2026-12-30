//! The project documents that a rendered 3D scene can use with or without scripts.

use crate::assets2d::{Registry, SceneAssets, hor_files};
use crate::components3d::{AssetPath, EnvironmentPresets3D, FieldSet3D, Garments3D, Materials3D, wrong_value};
use crate::hidl::documents::PresetKind;
use crate::scene::World;

/// Gives the scene the material, garment and environment files of its project.
pub fn provide_scene_looks(world: &mut World, registry: &Registry, assets: &SceneAssets) -> Vec<String> {
    let paths = hor_files(assets.assets().store());
    let (mut environments, mut materials, mut garments) = (Vec::new(), Vec::new(), Vec::new());
    for path in paths {
        if let Some(stem) = path.rsplit('/').next().and_then(|name| name.strip_suffix(".environment.hor")) {
            environments.push((stem.to_owned(), path));
        } else if path.ends_with(".material.hor") {
            materials.push(path);
        } else if path.ends_with(".garment.hor") {
            garments.push(path);
        }
    }
    provide_project_looks(world, registry, Some(assets), &environments, &materials, &garments)
}

pub(crate) fn read_environment_preset(
    registry: &Registry, assets: &SceneAssets, files: &[(String, String)], path: &str,
) -> Result<FieldSet3D, String> {
    let named = |name: &str| files.iter().find(|file| file.0 == name).map(|file| file.1.clone());
    let preset = FieldSet3D::load(PresetKind::Environment, path, |path| assets.text(path).map_err(|why| why.to_string()), named)?;
    match preset.fields.iter().find(|(name, _)| !registry.component_knows("Horizon.Rendering.Environment3D", name)) {
        Some((name, _)) => Err(format!("{path}: the environment has no field `{name}`")),
        None => Ok(preset),
    }
}

/// The host supplies the paths that its script catalog knows. Both callers initialize the same world resources.
pub(crate) fn provide_project_looks(
    world: &mut World, registry: &Registry, assets: Option<&SceneAssets>, environments: &[(String, String)], materials: &[String], garments: &[String],
) -> Vec<String> {
    let mut problems = Vec::new();
    if !environments.is_empty() || world.resources.get::<EnvironmentPresets3D>().is_some() {
        let presets = environments.iter().filter_map(|(_, path)| {
            let preset = assets.ok_or_else(|| "the game has no files".to_owned())
                .and_then(|assets| read_environment_preset(registry, assets, environments, path))
                .and_then(|preset| match wrong_value(&preset) {
                    Some(why) => Err(format!("{path}: {why}")),
                    None => Ok(preset),
                });
            match preset {
                Ok(preset) => Some((AssetPath::new(path), preset)),
                Err(why) => {
                    problems.push(format!("Can't apply the environment preset. {why}"));
                    None
                }
            }
        });
        world.resources.insert(EnvironmentPresets3D::new(presets));
        world.note_given();
    }
    if let Some(assets) = assets {
        let read = |path: &str| assets.text(path).map_err(|why| why.to_string());
        if !materials.is_empty() || world.resources.get::<Materials3D>().is_some() {
            let (files, wrong) = Materials3D::load(materials, read);
            files.provide(world);
            problems.extend(wrong.into_iter().map(|why| format!("Error in a material file. {why}")));
        }
        if !garments.is_empty() || world.resources.get::<Garments3D>().is_some() {
            let (files, wrong) = Garments3D::load(garments, read);
            files.provide(world);
            problems.extend(wrong.into_iter().map(|why| format!("Error in a garment file. {why}")));
        }
    }
    problems
}

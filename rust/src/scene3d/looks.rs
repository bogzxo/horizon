//! The project documents that a rendered 3D scene can use with or without scripts.

#[cfg(feature = "scripting")]
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}};

use crate::assets2d::{Registry, SceneAssets, hor_files};
use crate::components3d::{AssetPath, EnvironmentPresets3D, FieldSet3D, Garments3D, Materials3D, wrong_value};
use crate::hidl::documents::PresetKind;
use crate::scene::World;

#[cfg(feature = "scripting")]
#[derive(Default)]
pub(crate) struct SceneLooks {
    pub(crate) ready: bool,
    pub(crate) changed: bool,
    pub(crate) early_problems: BTreeSet<String>,
    source: RefCell<BTreeMap<String, Result<String, String>>>,
    visible: crate::scene::SeenChanges,
}

#[cfg(feature = "scripting")]
impl SceneLooks {
    pub(crate) fn notice(world: &mut World, path: &str) {
        if [".material.hor", ".garment.hor", ".environment.hor"].iter().any(|&end| path.ends_with(end)) {
            let path = AssetPath::new(path);
            let scene = world.resources.get_or_default::<Self>();
            scene.changed = true;
            scene.source.get_mut().remove(path.as_str());
        }
    }

    pub(crate) fn text(&self, assets: &SceneAssets, path: &str) -> Result<String, String> {
        self.source.borrow_mut().entry(path.to_owned())
            .or_insert_with(|| assets.text(path).map_err(|why| why.to_string())).clone()
    }
}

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
    provide_project_looks(world, registry, Some(assets), &environments, &materials, &garments, false, |path| assets.text(path).map_err(|why| why.to_string()))
}

/// Gives a scripted scene the materials its visible entities can use before the first fixed tick.
#[cfg(feature = "scripting")]
pub(crate) fn provide_referenced_materials(world: &mut World, assets: &SceneAssets, catalog: &[String]) -> Vec<String> {
    use crate::components3d::{Growth3D, Material3D, Road3D, Tube3D, building_materials};

    let mut scene = world.resources.remove::<SceneLooks>().unwrap_or_default();
    let cached = world.resources.get::<Materials3D>();
    let mut paths = BTreeSet::new();
    let mut want = |path: &AssetPath| {
        if path.as_str().ends_with(".material.hor") && cached.is_none_or(|files| !files.has_read(path)) {
            paths.insert(path.as_str().to_owned());
        }
    };
    let mut visit = |entity: &crate::scene::Entity| {
        for material in entity.enabled_components::<Material3D>() {
            want(&material.material);
            want(&material.layer.material);
        }
        for material in building_materials(entity) {
            want(&material.material);
        }
        for road in entity.enabled_components::<Road3D>() {
            want(&road.surface);
            want(&road.junction_surface);
        }
        for tube in entity.enabled_components::<Tube3D>() {
            want(&tube.material);
        }
        for growth in entity.enabled_components::<Growth3D>() {
            want(&growth.material);
        }
    };
    match world.changes_since(&mut scene.visible) {
        Some(changes) => changes.filter_map(|slot| world.entity_in(slot)).for_each(|(_, entity)| visit(entity)),
        None => world.iter().for_each(|(_, entity)| visit(entity)),
    }
    if paths.is_empty() {
        world.resources.insert(scene);
        return vec![];
    }
    let (files, wrong) = world.resources.remove::<Materials3D>().unwrap_or_default()
        .load_more(catalog, paths, |path| scene.text(assets, path));
    let problems = wrong.into_iter().map(|why| format!("Error in a material file. {why}"))
        .filter(|problem| scene.early_problems.insert(problem.clone())).collect();
    world.resources.insert(scene);
    files.provide(world);
    problems
}

pub(crate) fn read_environment_preset(
    registry: &Registry, assets: &SceneAssets, files: &[(String, String)], path: &str,
) -> Result<FieldSet3D, String> {
    let named = |name: &str| files.iter().find(|file| file.0 == name).map(|file| file.1.clone());
    let preset = FieldSet3D::load(PresetKind::Environment, path, |path| assets.text(path).map_err(|why| why.to_string()), named)?;
    check_environment(registry, path, preset)
}

fn check_environment(registry: &Registry, path: &str, preset: FieldSet3D) -> Result<FieldSet3D, String> {
    match preset.fields.iter().find(|(name, _)| !registry.component_knows("Horizon.Rendering.Environment3D", name)) {
        Some((name, _)) => Err(format!("{path}: the environment has no field `{name}`")),
        None => Ok(preset),
    }
}

/// The host supplies the paths that its script catalog knows. Both callers initialize the same world resources.
pub(crate) fn provide_project_looks(
    world: &mut World, registry: &Registry, assets: Option<&SceneAssets>, environments: &[(String, String)], materials: &[String], garments: &[String],
    reuse_materials: bool, read: impl Fn(&str) -> Result<String, String>,
) -> Vec<String> {
    let mut problems = Vec::new();
    if !environments.is_empty() || world.resources.get::<EnvironmentPresets3D>().is_some() {
        let presets = environments.iter().filter_map(|(_, path)| {
            let base = |name: &str| environments.iter().find(|file| file.0 == name).map(|file| file.1.clone());
            let preset = assets.ok_or_else(|| "the game has no files".to_owned())
                .and_then(|_| FieldSet3D::load(PresetKind::Environment, path, &read, base))
                .and_then(|preset| check_environment(registry, path, preset))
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
    if assets.is_some() {
        if !materials.is_empty() || world.resources.get::<Materials3D>().is_some() {
            let previous = if reuse_materials { world.resources.remove::<Materials3D>().unwrap_or_default() } else { Materials3D::default() };
            let (files, wrong) = previous.load_more(materials, materials.iter().cloned().collect(), &read);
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

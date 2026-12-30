//! What the scenes of a project will need, so that it can be cooked before anybody opens them.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use super::pack::{Wanted, each_document};
use crate::assets3d::{AssetPath, CookAhead, MeshSource};
use crate::components3d::{Garment3D, GarmentFile, wanted_of_meshes};

/// Finds what the 3D scenes and prefabs among `documents` show, those of the first one first, and behind them all of `models`,
/// which are the files of models in the project, that none of them shows. Paths are places in the project at `root`.
///
/// The ground of a terrain isn't among it, and what only a script names isn't either. Reads every document, so call it on a
/// thread that may take its time. `go_on` is asked before each of them, and with `false` the answer is `None`.
pub fn wanted_ahead(root: &Path, documents: &[String], models: &[String], go_on: &dyn Fn() -> bool) -> Option<Vec<CookAhead>> {
    let mut list = vec![];
    let mut shown = BTreeSet::new();
    let mut known = HashSet::new();
    for document in documents {
        if !go_on() {
            return None;
        }
        each_document(root, std::slice::from_ref(document), |path, world| {
            // One that can't be read is told to whoever opens it.
            let Ok(world) = world else { return };
            let mut wanted = Wanted::default();
            wanted.read(path, &world);
            // What is wrong with a garment is told by whoever shows it.
            let garments = world.query::<Garment3D>().filter_map(|(_, own)| std::fs::read_to_string(root.join(own.garment.file())).ok());
            for model in garments.filter_map(|text| Some(GarmentFile::read(&text).ok()?.model)) {
                wanted.models.insert((model, None, false));
            }
            let mut colliders = wanted_of_meshes(&world);
            for (path, plant, plant_sky) in wanted.models {
                shown.insert(path.file().to_owned());
                let colliders = colliders.remove(&path).unwrap_or_default();
                list.push(CookAhead::Mesh { source: MeshSource::File(path), plant, plant_sky, colliders });
            }
            list.extend(wanted.blocks.into_iter().map(|source| CookAhead::Mesh { source, plant: None, plant_sky: false, colliders: vec![] }));
            list.extend(wanted.textures.into_iter().map(|(source, kind)| CookAhead::Texture(source, kind)));
        });
    }
    let others = models.iter().filter(|model| !shown.contains(model.as_str()));
    list.extend(others.map(|model| {
        let source = MeshSource::File(AssetPath::new(model));
        CookAhead::Mesh { source, plant: None, plant_sky: false, colliders: vec![] }
    }));
    list.retain(|one| known.insert(format!("{one:?}")));
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_document_comes_first_and_models_that_nobody_shows_last() {
        let root = std::env::temp_dir().join(format!("horizon-wanted-ahead-{}", std::process::id()));
        std::fs::create_dir_all(root.join("scenes")).unwrap();
        let entity = |name: &str, model: &str, more: &str| format!("entity {name} {{ Mesh3D mesh {{ asset: \"models/{model}.obj\" }}{more} }}\n");
        let collider = ", Collider3D collider { shape: mesh }, scale: (2, 2, 2)";
        let write = |name: &str, text: String| std::fs::write(root.join("scenes").join(name), text).unwrap();
        let worn = ", Garment3D hat { garment: \"scenes/Hat.garment.hor\" }";
        write("Yard.scene.hor", format!("scene 3d\n{}{}", entity("Gate", "gate", collider), entity("Lamp", "lamp", "")));
        write("Hall.scene.hor", format!("scene 3d\n{}{}", entity("Lamp", "lamp", ""), entity("Chair", "chair", worn)));
        write("Hat.garment.hor", "let garment = { slot: \"hat\", model: \"models/hat.obj\" };".into());
        write("Flat.scene.hor", "scene 2d\nentity Coin { }".into());
        let documents = ["scenes/Hall.scene.hor", "scenes/Yard.scene.hor", "scenes/Flat.scene.hor", "scenes/Gone.scene.hor"].map(String::from);
        let models = ["models/bell.obj", "models/gate.obj"].map(String::from);
        let list = wanted_ahead(&root, &documents, &models, &|| true).unwrap();
        let told: Vec<_> = list
            .iter()
            .filter_map(|one| match one {
                CookAhead::Mesh { source: MeshSource::File(path), colliders, .. } => Some((path.as_str(), colliders.len())),
                _ => None,
            })
            .collect();
        let expected = [("models/chair.obj", 0), ("models/hat.obj", 0), ("models/lamp.obj", 0), ("models/gate.obj", 1), ("models/bell.obj", 0)];
        assert_eq!((told, list.len()), (expected.to_vec(), 5));
        assert!(wanted_ahead(&root, &documents, &models, &|| false).is_none());
        _ = std::fs::remove_dir_all(root);
    }
}

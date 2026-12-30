//! Reads the biome of a [`Landscape3D`], which is an ordinary prefab. The prefab is made in a world of its own, so its fields,
//! its nested prefabs and its poses mean the same as anywhere else.
use super::{Biome, CrownProfile, Habitat, Member, PlantGroup, Shrub, ground::Cover};
use crate::assets2d::{PrefabSpec, Registry};
use crate::assets3d::AssetPath;
use crate::components3d::{CoverKind3D, GroundCover3D, Landscape3D, Mesh3D, StandHabitat3D, Terrain3D, TerrainLayer3D, TreeStand3D};
use crate::scene::{Entity, EntityId, World};
use glam::Affine3;
use std::collections::BTreeSet;
use std::path::Path;
use crate::scene3d::pack::each_document;

mod runtime;
pub use runtime::{is_started, is_template, provide, remaining, start, start_with_edits, stop, take_warning, waits, wanted};
pub(crate) use runtime::Live;

/// What a [`Biome`] draws copies of.
#[derive(Clone, Debug, PartialEq)]
pub enum Template {
    Model(Mesh3D),
    /// The surface of a forest far away, with the colours of its vertices.
    Canopy,
    Ground(Box<Terrain3D>, Vec<TerrainLayer3D>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tree {
    pub template: usize,
    /// From the middle of the stand.
    pub offset: [f32; 3],
    /// In radians.
    pub yaw: f32,
    pub scale: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stand {
    /// Of its entity.
    pub name: String,
    pub habitat: StandHabitat3D,
    /// The template with all of its trees in one mesh. `None` for a single tree, and for trees that differ in more than their model.
    pub merged: Option<usize>,
    pub trees: Vec<Tree>,
}

/// A biome as its prefab has it, before any of its models is loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct Landscape {
    pub templates: Vec<Template>,
    pub stands: Vec<Stand>,
    /// With the name of the entity and its template.
    cover: Vec<(String, GroundCover3D, usize)>,
}

impl Landscape {
    /// `path` is that of the prefab. The error has a line for everything that is wrong with it.
    pub fn read(path: &str, prefab: &PrefabSpec, registry: &Registry) -> Result<Self, Vec<String>> {
        let mut world = World::new();
        let (root, report) = prefab.instantiate(&mut world, None, registry, &Default::default());
        let mut wrong: Vec<String> = report.failures.iter().map(|(entity, what, why)| format!("`{entity}`: {what}: {why}")).collect();
        wrong.extend(report.unknown_properties.iter().map(|field| format!("unknown field {field}")));

        let mut all = Self { templates: Vec::new(), stands: Vec::new(), cover: Vec::new() };
        let mut ground = None;
        each_below(&world, root, &mut |id| {
            let Some(entity) = world.entity(id) else { return false };
            if !entity.enabled {
                return false;
            }
            if let Some(terrain) = entity.enabled_components::<Terrain3D>().next() {
                if ground.is_none() {
                    ground = Some(Template::Ground(Box::new(terrain.clone()), entity.enabled_components().cloned().collect()));
                } else {
                    wrong.push(format!("`{}`: a biome has one entity with a Terrain3D", entity.name));
                }
            }
            if let Some(stand) = entity.enabled_components::<TreeStand3D>().next() {
                all.stand(&world, id, stand.habitat, merged(path, &world, root, id), &mut wrong);
                return false;
            }
            if let Some(&cover) = entity.enabled_components::<GroundCover3D>().next() {
                let first = all.cover.iter().find(|(_, other, _)| !cover.kind.can_be_several() && other.kind == cover.kind);
                match drawn(&world, id) {
                    Some(_) if let Some((first, ..)) = first => {
                        wrong.push(format!("`{first}` and `{}` have a GroundCover3D of the same kind. A biome can have only one", entity.name));
                    }
                    Some(mesh) => {
                        let template = all.template(mesh);
                        all.cover.push((entity.name.clone(), cover, template));
                    }
                    None => wrong.push(format!("`{}`: GroundCover3D needs a Mesh3D with an asset beside it", entity.name)),
                }
            }
            true
        });

        if !all.stands.iter().any(|stand| stand.habitat == StandHabitat3D::Mixed) {
            wrong.push("a biome needs a TreeStand3D with `habitat: mixed`".to_owned());
        }
        if ground.is_none() {
            wrong.push("a biome needs an entity with a Terrain3D and its TerrainLayer3D".to_owned());
        }
        if !wrong.is_empty() {
            return Err(wrong);
        }
        all.templates.push(Template::Canopy);
        all.templates.extend(ground);
        Ok(all)
    }

    fn stand(&mut self, world: &World, id: EntityId, habitat: StandHabitat3D, merged: Option<Mesh3D>, wrong: &mut Vec<String>) {
        let name = world.entity(id).map_or_else(String::new, |entity| entity.name.clone());
        let to_stand = world.world_matrix(id).unwrap_or(Affine3::IDENTITY).inverse();
        let mut trees = Vec::new();
        each_mesh_below(world, id, &mut |tree, mesh| {
            match world.world_matrix(tree).and_then(|at| upright(to_stand * at)) {
                Some((offset, yaw, scale)) => trees.push(Tree { template: self.template(mesh), offset, yaw, scale }),
                None => {
                    let name = world.entity(tree).map_or("", |entity| &*entity.name);
                    wrong.push(format!("`{name}`: a tree of a stand needs a scale above 0"));
                }
            }
        });
        if trees.is_empty() {
            wrong.push(format!("`{name}`: TreeStand3D needs entities with a Mesh3D below it"));
        }
        let merged = merged.map(|mesh| self.template(&mesh));
        self.stands.push(Stand { name, habitat, merged, trees });
    }

    /// The template of a model. The same model with the same fields has one.
    fn template(&mut self, mesh: &Mesh3D) -> usize {
        let there = self.templates.iter().position(|t| matches!(t, Template::Model(known) if known == mesh));
        there.unwrap_or_else(|| {
            self.templates.push(Template::Model(mesh.clone()));
            self.templates.len() - 1
        })
    }

    /// The names of the entities that hold the templates. No document can have an entity of such a name.
    ///
    /// A plant that somebody added is saved with the name of its model. So the name comes from the asset, and stays when the
    /// biome gets other entities or has them in another order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::with_capacity(self.templates.len());
        for template in &self.templates {
            let name = match template {
                Template::Model(mesh) => format!("landscape:{}", mesh.asset.as_str()),
                Template::Canopy => "landscape:#canopy".to_owned(),
                Template::Ground(..) => "landscape:#ground".to_owned(),
            };
            // One model can be there with other fields as well.
            let another = (2..).map(|number| format!("{name} {number}"));
            let free = std::iter::once(name.clone()).chain(another).find(|name| !names.contains(name));
            names.extend(free);
        }
        names
    }

    /// The templates whose crown [`biome`](Self::biome) asks for.
    fn measured(&self) -> BTreeSet<usize> {
        let trees = self.stands.iter().flat_map(|stand| &stand.trees).map(|tree| tree.template);
        let bushes = self.cover.iter().filter(|(_, cover, _)| cover.kind == CoverKind3D::Bush).map(|(.., template)| *template);
        trees.chain(bushes).collect()
    }

    /// What the cells are made of. `crown` measures the model of a template, once for each that needs it.
    pub fn biome(&self, of: &Landscape3D, mut crown: impl FnMut(usize) -> CrownProfile) -> Biome {
        let mut known: Vec<Option<CrownProfile>> = vec![None; self.templates.len()];
        let mut crown = |template: usize| known[template].get_or_insert_with(|| crown(template)).clone();
        let groups = self.stands.iter().map(|stand| PlantGroup {
            habitat: match stand.habitat {
                StandHabitat3D::Mixed => Habitat::Mixed,
                StandHabitat3D::Bank => Habitat::Bank,
                StandHabitat3D::Edge => Habitat::Edge,
                StandHabitat3D::Snag => Habitat::Snag,
            },
            template: stand.merged,
            members: stand
                .trees
                .iter()
                .map(|&Tree { template, offset, yaw, scale }| Member { crown: crown(template), template, offset, yaw, scale })
                .collect(),
        });
        let groups: Vec<_> = groups.collect();
        let several = |kind| self.cover.iter().filter(move |(_, cover, _)| cover.kind == kind);
        let all = |kind| several(kind).map(|(.., template)| *template).collect::<Vec<_>>();
        let one = |kind| several(kind).map(|(.., template)| *template).next();
        let trees: usize = self.stands.iter().map(|stand| stand.trees.len()).sum();
        // Every stand counts with the places of the largest one. The smaller ones leave some of theirs empty.
        let places = self.stands.iter().map(|stand| stand.trees.len()).max().unwrap_or(0);
        let shrubs: Vec<_> = several(CoverKind3D::Bush)
            .map(|&(_, cover, template)| Shrub { template, proxy: template, height: crown(template).height, moisture: cover.moisture.clamp(0.0, 1.0) })
            .collect();
        Biome {
            cover: Cover {
                flowers: all(CoverKind3D::Flower),
                grass: one(CoverKind3D::Grass),
                fern: one(CoverKind3D::Fern),
                small_fern: one(CoverKind3D::SmallFern),
                scrub: one(CoverKind3D::Scrub),
                sapling: one(CoverKind3D::Sapling),
                roots: one(CoverKind3D::Roots),
                litter: one(CoverKind3D::Branch),
                debris: all(CoverKind3D::Debris),
                deadwood: one(CoverKind3D::Deadwood),
                rocks: all(CoverKind3D::Rock),
                gravel: one(CoverKind3D::Gravel),
                reeds: one(CoverKind3D::Reed),
                cattail: one(CoverKind3D::Cattail),
                sedge: one(CoverKind3D::Sedge),
                ..Default::default()
            },
            names: self.names(),
            seed: of.seed,
            side: of.cells(),
            trees: of.stands(trees as f64 / self.stands.len() as f64) * places as u64,
            groups,
            canopy: self.templates.len() - 2,
            terrain: self.templates.len() - 1,
            bushes: if shrubs.is_empty() { 0 } else { of.bushes() },
            shrubs,
        }
    }
}

/// Calls `see` for an entity and those below it, in the order of the document. It says whether to go on below.
fn each_below(world: &World, id: EntityId, see: &mut impl FnMut(EntityId) -> bool) {
    if see(id) {
        for &child in world.children_of(id).unwrap_or_default() {
            each_below(world, child, see);
        }
    }
}

/// Calls `see` for the meshes below an entity that can be seen, without its own.
fn each_mesh_below(world: &World, id: EntityId, see: &mut impl FnMut(EntityId, &Mesh3D)) {
    for &child in world.children_of(id).unwrap_or_default() {
        each_below(world, child, &mut |id| {
            if let Some(mesh) = drawn(world, id) {
                see(id, mesh);
            }
            world.entity(id).is_some_and(|entity| entity.enabled)
        });
    }
}

/// The mesh of all trees of a stand, which is cooked from the entity of the stand in the prefab at `path`.
fn merged(path: &str, world: &World, root: EntityId, stand: EntityId) -> Option<Mesh3D> {
    let mut meshes = Vec::new();
    each_mesh_below(world, stand, &mut |_, mesh| meshes.push(mesh.clone()));
    let first = meshes.first()?;
    let alike = |mesh: &Mesh3D| Mesh3D { asset: first.asset.clone(), ..mesh.clone() } == *first;
    (meshes.len() > 1 && meshes.iter().all(alike))
        .then(|| Mesh3D { asset: AssetPath::new(path).with_part(&name_below(world, root, stand)), ..first.clone() })
}

/// The names from below `root` to an entity, such as `Woods/Oaks`.
fn name_below(world: &World, root: EntityId, id: EntityId) -> String {
    let above = std::iter::successors(Some(id), |&id| world.parent_of(id).flatten());
    let mut names: Vec<&str> = above.take_while(|&id| id != root).filter_map(|id| Some(&*world.entity(id)?.name)).collect();
    names.reverse();
    names.join("/")
}

/// Whether the prefab that is alone in this world can be the biome of a landscape.
pub(in crate::scene3d) fn is_biome(world: &World) -> bool {
    let has = |what: fn(&Entity) -> bool| world.iter().any(|(_, entity)| what(entity));
    has(|entity| entity.components::<Terrain3D>().next().is_some()) && has(|entity| entity.components::<TreeStand3D>().next().is_some())
}

/// The merged meshes that a landscape with this biome asks for. The prefab is alone in the world.
pub(in crate::scene3d) fn merged_stands(path: &str, world: &World) -> Vec<Mesh3D> {
    let mut stands = Vec::new();
    for &root in world.roots() {
        each_below(world, root, &mut |id| {
            let Some(entity) = world.entity(id) else { return false };
            let is_stand = entity.enabled_components::<TreeStand3D>().next().is_some();
            if is_stand {
                stands.extend(merged(path, world, root, id));
            }
            entity.enabled && !is_stand
        });
    }
    stands
}

/// The models below an entity of a prefab, or of all of it, and where each stands from there. `root` is the folder of the project.
pub(crate) fn parts_of_prefab(root: &Path, prefab: &str, part: Option<&str>) -> Result<Vec<(AssetPath, Affine3)>, String> {
    let mut found = Err(format!("`{prefab}` isn't a 3D prefab"));
    each_document(root, &[prefab.to_owned()], |_, world| {
        found = world.and_then(|world| {
            let mut id = *world.roots().first().ok_or("the prefab is empty")?;
            for name in part.into_iter().flat_map(|part| part.split('/')) {
                let mut children = world.children_of(id).unwrap_or_default().iter();
                let child = children.find(|&&child| world.entity(child).is_some_and(|child| child.name == name));
                id = *child.ok_or_else(|| format!("the prefab has no entity `{}`", part.unwrap_or_default()))?;
            }
            let from_here = world.world_matrix(id).unwrap_or(Affine3::IDENTITY).inverse();
            let mut parts = Vec::new();
            each_mesh_below(&world, id, &mut |id, mesh| {
                parts.extend(world.world_matrix(id).map(|at| (mesh.asset.clone(), from_here * at)));
            });
            if parts.is_empty() { Err("the entity has no Mesh3D with an asset below it".to_owned()) } else { Ok(parts) }
        });
    });
    found
}

fn drawn(world: &World, id: EntityId) -> Option<&Mesh3D> {
    world.entity(id).filter(|entity| entity.enabled)?.enabled_components::<Mesh3D>().find(|mesh| mesh.visible && !mesh.asset.as_str().is_empty())
}

/// Where a tree is in its stand, how far it is turned and how large it is. Trees in a landscape stand upright, so a tilt
/// is left out.
fn upright(at: Affine3) -> Option<([f32; 3], f32, f32)> {
    let scale = at.matrix3.determinant().cbrt();
    let along = at.matrix3.x_axis;
    let yaw = (-along.z).atan2(along.x);
    (scale.is_normal() && scale > 0.0 && at.translation.is_finite()).then_some((at.translation.to_array(), yaw, scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIOME: &str = r#"prefab 3d
entity Biome {
    entity Ground {
        Terrain3D ground { sharpness: 0.6 },
        TerrainLayer3D grass { tile_size: 2.5 },
        TerrainLayer3D rock { paint: blue },
    },
    entity Beeches {
        position: (100, 0, 0),
        TreeStand3D stand {},
        entity A { position: (2, 0, 1), rotation: (0, 90, 0), scale: (1.5, 1.5, 1.5), Mesh3D mesh { asset: "models/beech.glb", wind: tree } },
        entity B { position: (-3, 0, 0), Mesh3D mesh { asset: "models/oak.glb", wind: tree } },
    },
    entity Willows {
        TreeStand3D stand { habitat: bank },
        entity A { Mesh3D mesh { asset: "models/beech.glb", wind: tree } },
        entity B { position: (4, 0, 0), Mesh3D mesh { asset: "models/willow.glb", wind: tree } },
    },
    entity Daisy { GroundCover3D cover { kind: flower }, Mesh3D mesh { asset: "models/daisy.glb" } },
    entity More { GroundCover3D cover { kind: flower }, Mesh3D mesh { asset: "models/daisy.glb" } },
    entity Hazel { GroundCover3D cover { kind: bush, moisture: 0.8 }, Mesh3D mesh { asset: "models/hazel.glb" } },
    entity Fern { GroundCover3D cover { kind: fern }, Mesh3D mesh { asset: "models/fern.glb" } },
}
"#;

    fn read(prefab: &str) -> Result<Landscape, Vec<String>> {
        Landscape::read("prefabs/forest.prefab.hor", &PrefabSpec::parse(prefab).unwrap(), &Registry::standard())
    }

    fn beech(landscape: &Landscape) -> &Mesh3D {
        let Template::Model(beech) = &landscape.templates[0] else { panic!("no model") };
        beech
    }

    fn crown(template: usize) -> CrownProfile {
        CrownProfile { radius: 2.0, height: 5.0 + template as f32, pointed: false, color: [0.1, 0.2, 0.05], heights: Vec::new() }
    }

    #[test]
    fn a_prefab_becomes_a_biome_that_streams() {
        let landscape = read(BIOME).unwrap();
        let of = Landscape3D { size: 1536.0, seed: 73, ..Default::default() };
        let mut measured = Vec::new();
        let biome = landscape.biome(&of, |template| {
            measured.push(template);
            crown(template)
        });
        // Beech, oak and both together, willow with the beech, daisy, hazel and fern, then the canopy and the ground.
        assert_eq!((biome.names.len(), biome.canopy, biome.terrain), (10, 8, 9));
        assert_eq!(measured, [0, 1, 3, 6], "each model is measured once");
        assert_eq!(measured, Vec::from_iter(landscape.measured()));
        assert_eq!((biome.side, biome.seed), (12, 73));
        assert_eq!(biome.cover.flowers, [5, 5]);
        assert_eq!((biome.cover.fern, biome.cover.reeds), (Some(7), None));
        assert_eq!((biome.shrubs[0].template, biome.shrubs[0].height, biome.shrubs[0].moisture), (6, 11.0, 0.8));
        assert_eq!(biome.groups.iter().map(|g| (g.habitat, g.template)).collect::<Vec<_>>(), [(Habitat::Mixed, Some(2)), (Habitat::Bank, Some(4))]);
        assert_eq!(biome.groups[1].members[0].template, 0, "both stands share the beech");
        let Template::Ground(terrain, layers) = &landscape.templates[9] else { panic!("no ground") };
        assert_eq!((terrain.sharpness, layers.len()), (0.6, 2));

        let trees = biome.trees;
        let streaming = biome.streaming().unwrap();
        assert_eq!(streaming.source.count(), trees);
    }

    #[test]
    fn a_model_keeps_its_name_when_the_biome_changes() {
        let before = read(BIOME).unwrap().names();
        assert_eq!(before[..3], ["landscape:models/beech.glb", "landscape:models/oak.glb", "landscape:prefabs/forest.prefab.hor#Beeches"]);
        assert_eq!(before[8..], ["landscape:#canopy", "landscape:#ground"]);

        let first = "    entity Moss { GroundCover3D cover { kind: rock }, Mesh3D mesh { asset: \"models/moss.glb\" } },\n    entity Ground {";
        let after = read(&BIOME.replace("    entity Ground {", first)).unwrap().names();
        assert_eq!(after[0], "landscape:models/moss.glb");
        assert_eq!(after[1..], before);

        // The same model with another field is a template of its own.
        let two = BIOME.replacen("models/daisy.glb\"", "models/daisy.glb\", cast_shadows: off", 1);
        let two = read(&two).unwrap().names();
        assert_eq!(two[5..7], ["landscape:models/daisy.glb", "landscape:models/daisy.glb 2"]);
    }

    #[test]
    fn a_landscape_with_nothing_but_a_biome_has_forest_bushes_and_water() {
        let of = Landscape3D { biome: AssetPath::new("prefabs/forest.prefab.hor"), ..Default::default() };
        let biome = read(BIOME).unwrap().biome(&of, crown);
        assert_eq!((biome.side, biome.trees, biome.bushes), (32, 805_306, 80_531));
        assert!(biome.streaming().unwrap().source.has_water());
    }

    #[test]
    fn stands_can_have_different_sizes_and_only_like_trees_are_merged() {
        let prefab = BIOME
            .replace("entity B { position: (4, 0, 0), Mesh3D mesh { asset: \"models/willow.glb\", wind: tree } },", "");
        let landscape = read(&prefab).unwrap();
        let stands: Vec<_> = landscape.stands.iter().map(|stand| (stand.merged, stand.trees.len())).collect();
        assert_eq!(stands, [(Some(2), 2), (None, 1)]);
        let Template::Model(merged) = &landscape.templates[2] else { panic!("no model") };
        assert_eq!((merged.asset.split(), merged.plant()), (("prefabs/forest.prefab.hor", Some("Beeches")), beech(&landscape).plant()));
        let still = read(&BIOME.replacen("models/oak.glb\", wind: tree", "models/oak.glb\"", 1)).unwrap();
        assert_eq!(still.stands[0].merged, None, "one mesh has one wind");

        let of = Landscape3D { size: 1536.0, ..Default::default() };
        let biome = landscape.biome(&of, crown);
        // Three trees in two stands, and two places in each of them.
        assert_eq!(biome.trees, of.stands(1.5) * 2);
        let trees = biome.trees;
        assert_eq!(biome.streaming().unwrap().source.count(), trees);
    }

    #[test]
    fn a_tree_stands_in_the_landscape_as_in_its_stand() {
        let tree = read(BIOME).unwrap().stands[0].trees[0];
        // From the middle of the stand, which is at 100 m itself.
        assert!(glam::Vec3::from(tree.offset).abs_diff_eq(glam::Vec3::new(2.0, 0.0, 1.0), 1e-4), "{tree:?}");
        assert!((tree.yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-4 && (tree.scale - 1.5).abs() < 1e-4, "{tree:?}");
    }

    #[test]
    fn what_is_off_does_not_grow() {
        let fewer = BIOME.replace("entity Fern {", "entity Fern { enabled: false,").replace("models/hazel.glb\"", "models/hazel.glb\", visible: false");
        let wrong = read(&fewer).unwrap_err();
        assert!(matches!(&wrong[..], [one] if one.contains("`Hazel`") && one.contains("Mesh3D")), "{wrong:?}");
        let landscape = read(&BIOME.replace("entity Fern {", "entity Fern { enabled: false,")).unwrap();
        assert_eq!(landscape.templates.len(), 9);
    }

    #[test]
    fn everything_wrong_is_said_at_once() {
        let wrong = |prefab: &str| read(prefab).unwrap_err().join("\n");
        let empty = wrong("prefab 3d entity Biome { }");
        assert!(empty.contains("habitat: mixed") && empty.contains("Terrain3D"), "{empty}");

        let two_ferns = BIOME.replace("kind: flower", "kind: fern");
        assert_eq!(wrong(&two_ferns).lines().count(), 2, "{}", wrong(&two_ferns));
        assert!(wrong(&two_ferns).contains("`Daisy` and `More`"), "{}", wrong(&two_ferns));

        let bare = BIOME.replace("entity B { position: (4, 0, 0), Mesh3D", "entity C {}, entity B { position: (4, 0, 0), scale: (0, 0, 0), Mesh3D");
        assert!(wrong(&bare).contains("scale above 0"), "{}", wrong(&bare));
    }
}

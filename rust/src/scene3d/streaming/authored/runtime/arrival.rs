//! Prepare plain mesh roots in small groups. The distant surface stays in
//! place until all roots can be enabled in their original order together.
use super::*;

const PARTS: usize = 32;

#[derive(Default)]
pub(super) struct Arrival {
    next: usize,
    hidden: Vec<(usize, EntityId)>,
    report: SpawnReport,
}

fn plain(spec: &EntitySpec) -> bool {
    spec.enabled
        && spec.children.is_empty()
        && matches!(spec.components.as_slice(), [one] if one.type_name == "Mesh3D")
}

impl Arrival {
    /// Return true after doing work so the caller yields until the next tick.
    fn advance(
        &mut self,
        scene: &SceneSpec,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
    ) -> bool {
        let mut batch = SceneSpec {
            name: String::new(),
            scene_type: scene.scene_type.clone(),
            properties: vec![],
            entities: vec![],
        };
        let mut indices = Vec::new();
        while self.next < scene.entities.len() && indices.len() < PARTS {
            let index = self.next;
            self.next += 1;
            if plain(&scene.entities[index]) {
                let mut spec = scene.entities[index].clone();
                spec.enabled = false;
                batch.entities.push(spec);
                indices.push(index);
            }
        }
        if indices.is_empty() {
            return false;
        }
        let (ids, report) = batch.add_under(world, None, registry, assets);
        self.hidden.extend(indices.into_iter().zip(ids));
        self.absorb(report);
        true
    }

    fn absorb(&mut self, report: SpawnReport) {
        self.report.spawned += report.spawned;
        self.report.merged += report.merged;
        self.report.failures.extend(report.failures);
        self.report
            .unknown_components
            .extend(report.unknown_components);
        self.report
            .unknown_properties
            .extend(report.unknown_properties);
    }

    /// The safety ring can finish this at any point, even before the last batch.
    pub(super) fn finish(
        mut self,
        mut scene: SceneSpec,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
    ) -> (Vec<EntityId>, SpawnReport) {
        let mut ready = self.hidden.iter().peekable();
        let mut index = 0;
        scene.entities.retain(|_| {
            let staged = ready.next_if(|(i, _)| *i == index).is_some();
            index += 1;
            !staged
        });
        let (other, report) = scene.add_under(world, None, registry, assets);
        self.absorb(report);
        let mut other = other.into_iter();
        let mut hidden = self.hidden.into_iter().peekable();
        let roots = (0..index)
            .map(|i| {
                if let Some((_, id)) = hidden.next_if(|(n, _)| *n == i) {
                    world.set_entity_enabled(id, true);
                    id
                } else {
                    other.next().unwrap()
                }
            })
            .collect();
        (roots, self.report)
    }
}

impl Runtime {
    pub(super) fn prepare_parts(
        &mut self,
        world: &mut World,
        registry: &Registry,
        assets: Option<&SceneAssets>,
        protected: &HashSet<Key>,
    ) -> bool {
        let Some(change) = self.pending.front() else {
            return false;
        };
        for (key, _, cell) in &change.add {
            let Some(scene) = &cell.authored else {
                continue;
            };
            if scene.entities.len() <= PARTS
                || self.loaded.contains_key(key)
                || protected.contains(key)
            {
                continue;
            }
            if self
                .arrivals
                .entry(*key)
                .or_default()
                .advance(scene, world, registry, assets)
            {
                return true;
            }
        }
        false
    }
}

#[derive(Default)]
pub(super) struct Budget {
    cells: usize,
    bytes: u64,
}

impl Budget {
    /// A cut is indivisible. Always admit the first to avoid starvation.
    pub(super) fn admit(&mut self, change: &super::super::super::Change<Cell>) -> bool {
        let count = change.add.len();
        let bytes = change
            .add
            .iter()
            .map(|(_, _, cell)| cell.surfaces.bytes())
            .sum::<u64>();
        if self.cells != 0 && (self.cells + count > 8 || self.bytes + bytes > 2 * 1024 * 1024) {
            return false;
        }
        self.cells += count;
        self.bytes += bytes;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_street_activates_once_in_order() {
        let mut text = String::from("scene 3d\n");
        for i in 0..73 {
            if i == 7 {
                text.push_str("entity Part7 { PrototypeBlock3D block {} }\n");
            } else {
                text.push_str(&format!(
                    "entity Part{i} {{ Mesh3D mesh {{ asset: \"models/house.gltf\" }} }}\n"
                ));
            }
        }
        let scene = SceneSpec::parse(&text).unwrap();
        let registry = Registry::standard();
        for steps in 1..=3 {
            let mut world = World::new();
            let mut work = Arrival::default();
            for _ in 0..steps {
                assert!(work.advance(&scene, &mut world, &registry, None));
            }
            assert_eq!(work.hidden.len(), (steps * PARTS).min(72));
            assert!(
                work.hidden
                    .iter()
                    .all(|&(_, id)| !world.hierarchy_enabled(id))
            );
            let (ids, report) = work.finish(scene.clone(), &mut world, &registry, None);
            assert_eq!(report.spawned, 73);
            assert_eq!(ids.len(), 73);
            assert_eq!(world.roots().len(), 73);
            for (i, id) in ids.into_iter().enumerate() {
                assert!(world.hierarchy_enabled(id));
                assert_eq!(world.entity(id).unwrap().name, format!("Part{i}"));
            }
        }
    }
}

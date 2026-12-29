//! Between resident plant fields and a six-pixel canopy, reuse the roots
//! sampled for that canopy, and one mesh and material run per source asset.
use super::*;
use crate::scene3d::streaming::authored::{Display, Runtime, Stand};

struct Batch {
    stands: Arc<[Stand]>,
    groups: Vec<u32>,
    count: usize,
    age: u32,
}

#[derive(Default)]
pub(super) struct Forest {
    batches: HashMap<Node, Batch>,
    models: BTreeMap<String, GpuInstance>,
    reported: usize,
}

fn projected(camera: Camera, diameter: f32, distance: f32) -> f32 {
    match camera.projection {
        Projection3D::Perspective { fov } => {
            diameter * 540. / ((0.5 * fov.to_radians()).tan() * distance.max(1.))
        }
        Projection3D::Orthographic { height } => diameter * 1080. / height.max(0.01),
    }
}

fn template(renderer: &mut Extractor3D, owner: EntityId, camera: Camera) -> Option<GpuInstance> {
    let at = *renderer.heads.get(owner.index())? as usize;
    let slot = renderer.slots.get(at)?.as_ref()?;
    if slot.component.owner != owner {
        return None;
    }
    let mesh = slot.mesh?;
    let run = slot.materials?;
    let mut flags = INSTANCE_VISIBLE | drawn_as(slot.raster, slot.glass, &Affine3::IDENTITY);
    if slot.sways {
        flags |= INSTANCE_SWAYS;
        if matches!(&slot.shape, Shape::Mesh(m) if m.wind == WindKind3D::Tree) {
            flags |= INSTANCE_SLOW;
        }
    }
    // The owning mesh is hidden. Keep the coarse texture mips in use.
    if let Some(textures) = slot.textures {
        renderer.sights[at] = Some(Sight {
            low: camera.position - Vec3::splat(1.),
            high: camera.position + Vec3::splat(1.),
            scale: 0.02,
            textures,
        });
    }
    Some(GpuInstance {
        mesh: mesh.0,
        material_base: renderer.materials.base(run),
        // Ring three without CANOPY_SURFACE uses normal projected error
        // but yields page bandwidth to loaded plant fields.
        user: 3 << VEGETATION_SHIFT,
        flags,
        max_scale: 1.,
        ..GpuInstance::zeroed()
    })
}

impl Batch {
    fn write(&mut self, renderer: &mut Extractor3D, templates: &BTreeMap<String, GpuInstance>) {
        let count = self.stands.iter().map(|s| s.roots.len()).sum::<usize>();
        while self.groups.len() < count.div_ceil(64) {
            self.groups.push(renderer.group());
        }
        self.count = 0;
        for stand in self.stands.iter() {
            let model = templates[&stand.asset];
            for tree in &stand.roots {
                let at = self.groups[self.count / 64] as usize + self.count % 64;
                let placement = Placement {
                    template: 0,
                    transform: Affine3::from_scale_rotation_translation(
                        Vec3::splat(tree.scale),
                        glam::Quat::from_rotation_y(tree.yaw),
                        tree.position,
                    ),
                    tint: crops::plant_tint(tree.own),
                };
                let mut placed = instance(model, placement);
                fade_instance(&mut placed, self.age, true);
                renderer.write(at, placed);
                self.count += 1;
            }
        }
        for i in self.count..self.groups.len() * 64 {
            renderer.write(self.groups[i / 64] as usize + i % 64, GpuInstance::zeroed());
        }
    }

    fn fade(&self, renderer: &mut Extractor3D) {
        for i in 0..self.count {
            let at = self.groups[i / 64] as usize + i % 64;
            let mut placed = renderer.instances[at];
            fade_instance(&mut placed, self.age, true);
            renderer.write(at, placed);
        }
    }
}

impl Forest {
    pub(super) fn coverage(&self, node: Node) -> u32 {
        self.batches.get(&node).map_or(0, |b| b.age)
    }

    pub(super) fn sync(
        &mut self,
        renderer: &mut Extractor3D,
        world: &World,
        camera: Option<Camera>,
        loading: bool,
    ) -> bool {
        let display = world.resources.get::<Display>();
        let live = world.resources.get::<Runtime>();
        let mut changed = false;
        let mut rebind = false;
        if let (Some(runtime), Some(camera)) = (live, camera) {
            self.models
                .retain(|name, _| runtime.tree_models.contains_key(name));
            for (asset, &owner) in &runtime.tree_models {
                if let Some(now) = template(renderer, owner, camera) {
                    if self.models.get(asset).is_none_or(|old| {
                        (old.mesh, old.material_base, old.flags)
                            != (now.mesh, now.material_base, now.flags)
                    }) {
                        self.models.insert(asset.clone(), now);
                        rebind = true;
                    }
                } else {
                    self.models.remove(asset);
                }
            }
        } else {
            self.models.clear();
        }
        let models = &self.models;
        let wanted = |key: Node, was: bool| {
            let pair = display?.meshes.get(&key)?;
            let camera = camera?;
            if pair.stands.is_empty() || !pair.stands.iter().all(|s| models.contains_key(&s.asset))
            {
                return None;
            }
            let diameter = pair
                .stands
                .iter()
                .map(|s| s.diameter)
                .fold(0.0_f32, f32::max);
            let distance = key.distance(Vec2::new(camera.position.x, camera.position.z));
            let pixels = projected(camera, diameter, distance);
            (pair.canopy.is_none() || pixels >= if was { 5.5 } else { 6.0 }).then_some(&pair.stands)
        };
        self.batches.retain(|&key, batch| {
            if live.is_none() || batch.stands.iter().any(|s| !models.contains_key(&s.asset)) {
                renderer.give_back(std::mem::take(&mut batch.groups));
                changed = true;
                return false;
            }
            let previous = batch.age;
            let mut rebuild = rebind;
            if let Some(stands) = wanted(key, true) {
                if !Arc::ptr_eq(stands, &batch.stands) {
                    batch.stands = stands.clone();
                    rebuild = true;
                }
                batch.age = (batch.age + 1).min(6);
            } else if !loading || display.is_some_and(|d| d.meshes.contains_key(&key)) {
                batch.age = batch.age.saturating_sub(1);
            }
            if batch.age == 0 {
                renderer.give_back(std::mem::take(&mut batch.groups));
                changed = true;
                return false;
            }
            if rebuild {
                batch.write(renderer, models);
            } else if previous != batch.age {
                batch.fade(renderer);
            }
            changed |= previous != batch.age;
            true
        });
        if let Some(display) = display {
            for &key in display.meshes.keys() {
                if self.batches.contains_key(&key) {
                    continue;
                }
                let Some(stands) = wanted(key, false) else {
                    continue;
                };
                let mut batch = Batch {
                    stands: stands.clone(),
                    groups: Vec::new(),
                    count: 0,
                    age: 1,
                };
                batch.write(renderer, models);
                self.batches.insert(key, batch);
                changed = true;
            }
        }
        if changed
            && self.batches.len() > self.reported
            && std::env::var_os("HORIZON_STREAM_LOG").is_some()
        {
            let roots: usize = self.batches.values().map(|b| b.count).sum();
            crate::core::log_info!(
                "Distant plant models in {} cells, {} instances",
                self.batches.len(),
                roots
            );
            self.reported = self
                .batches
                .len()
                .next_power_of_two()
                .saturating_sub(1)
                .max(self.batches.len());
        }
        changed
    }
}

#[cfg(test)]
#[test]
fn crown_threshold_is_in_vertical_reference_pixels() {
    let camera = Camera {
        projection: Projection3D::Perspective { fov: 90. },
        ..Default::default()
    };
    assert!((projected(camera, 6., 540.) - 6.).abs() < 0.001);
    assert!(projected(camera, 6., 1080.) < 5.5);
    let ortho = Camera {
        projection: Projection3D::Orthographic { height: 1080. },
        ..camera
    };
    assert_eq!(projected(ortho, 6., 8000.), 6.);
}

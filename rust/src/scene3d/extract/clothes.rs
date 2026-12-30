//! What figures wear, see [`Garment3D`]. A garment is an instance of its own with a pose of its own. Its bones go where those of the
//! figure go, whose pose is there already, so it is only carried over from the one to the other.

use std::borrow::Cow;

use glam::Affine3A;
use horizon_motion::Role;

use super::*;
use crate::components3d::{Garment3D, GarmentFile, Rigs3D, worn};
use crate::render3d::nanite::mesh3d::rig::Rig;

/// Ways that nobody goes any more are forgotten when there are so many.
const MOST_WAYS: usize = 64;

/// A garment on somebody, for [`Shape::Garment`].
#[derive(Clone, PartialEq)]
pub(super) struct Garment {
    own: Garment3D,
    file: Arc<GarmentFile>,
    /// The model with what the figure says about being drawn.
    pub mesh: Mesh3D,
    /// The fabric, if the file names one.
    pub looks: Vec<Material3D>,
}

impl Garment {
    fn new(own: &Garment3D, file: &Arc<GarmentFile>, body: &Mesh3D) -> Self {
        let has_fabric = !file.fabric.is_empty();
        let mesh = Mesh3D {
            asset: file.model.clone(),
            cast_shadows: body.cast_shadows,
            lod_bias: body.lod_bias,
            tint: if has_fabric { Color::WHITE } else { own.tint },
            ..Default::default()
        };
        let looks = if has_fabric { vec![Material3D::of(file.fabric.clone())] } else { vec![] };
        Self { own: own.clone(), file: file.clone(), mesh, looks }
    }

    pub fn layer(&self) -> u8 {
        self.file.layer()
    }

    fn is(&self, own: &Garment3D, file: &Arc<GarmentFile>, body: &Mesh3D) -> bool {
        self.own == *own && Arc::ptr_eq(&self.file, file) && self.mesh.cast_shadows == body.cast_shadows && self.mesh.lod_bias == body.lod_bias
    }

    /// The fabric in the color and the density of this garment.
    pub fn finish(&self, looks: &mut [Cow<Material3D>]) {
        let (tint, denier, wear) = (self.own.tint, self.own.denier, self.own.wear);
        for look in looks.iter_mut().filter(|_| tint != Color::WHITE || denier > 0.0 || wear != 1.0) {
            let look = look.to_mut();
            look.base_color *= Vec4::new(tint.r, tint.g, tint.b, tint.a);
            if denier > 0.0 {
                look.sheer.denier = denier;
            }
            look.wear.amount *= wear.clamp(0.0, 1.0);
        }
    }
}

/// How the bones of a garment follow those of a figure: by bone of the garment, the bone of the figure and what comes before it.
struct Way {
    body: Arc<Rig>,
    own: Arc<Rig>,
    /// `None` if they have no bone in common.
    bones: Option<Arc<[(u32, Affine3A)]>>,
}

#[derive(Default)]
pub(super) struct Clothes {
    ways: Vec<Way>,
    /// One sentence for each garment that can't be worn.
    faults: HashMap<ComponentId, String>,
    /// Room for the bones of a garment while it is written.
    pub places: Vec<Affine3A>,
}

impl Clothes {
    fn note(&mut self, id: ComponentId, fault: Option<String>) {
        match fault {
            None => drop(self.faults.remove(&id)),
            Some(fault) if self.faults.get(&id) == Some(&fault) => {}
            Some(fault) => {
                crate::core::log_warning!("{fault}.");
                self.faults.insert(id, fault);
            }
        }
    }

    /// Whether nothing is known that keeps a garment from being worn.
    pub fn fits(&self, id: ComponentId) -> bool {
        !self.faults.contains_key(&id)
    }

    fn way(&mut self, body: &Arc<Rig>, own: &Arc<Rig>) -> Option<Arc<[(u32, Affine3A)]>> {
        if let Some(way) = self.ways.iter().find(|way| Arc::ptr_eq(&way.body, body) && Arc::ptr_eq(&way.own, own)) {
            return way.bones.clone();
        }
        if self.ways.len() >= MOST_WAYS {
            self.ways.clear();
        }
        let bones = way(body, own).map(Arc::from);
        self.ways.push(Way { body: body.clone(), own: own.clone(), bones: bones.clone() });
        bones
    }
}

/// Some programs write the name of the figure before that of the bone.
fn plain(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn way(body: &Rig, own: &Rig) -> Option<Vec<(u32, Affine3A)>> {
    // The soft bones of a joint lie where its other ones do until they are shaken.
    let is_soft = |rig: &Rig, bone: usize| rig.soft.regions.iter().any(|region| region.bones.iter().any(|soft| usize::from(*soft) == bone));
    let name = |rig: &Rig, bone: usize| rig.joints.get(rig.bones[bone].joint as usize).map_or(String::new(), |joint| plain(&joint.name).to_owned());
    let mut stiff = HashMap::<String, u32>::new();
    for bone in (0..body.bones.len()).filter(|bone| !is_soft(body, *bone)) {
        stiff.entry(name(body, bone)).or_insert(bone as u32);
    }
    // For each joint the nearest one above it that the figure has too, as a skirt has bones that only it has.
    let mut known: Vec<Option<(usize, u32)>> = Vec::with_capacity(own.joints.len());
    for (at, joint) in own.joints.iter().enumerate() {
        let above = || joint.parent.and_then(|parent| *known.get(parent as usize)?);
        known.push(stiff.get(plain(&joint.name)).map(|bone| (at, *bone)).or_else(above));
    }
    let first = known.iter().flatten().next().copied()?;
    let rest = own.joints_of(&own.rest());
    let soft_one = |bone: usize| {
        let region = own.soft.regions.iter().find(|region| region.bones.iter().any(|soft| usize::from(*soft) == bone))?;
        let same = body.soft.regions.iter().find(|other| (other.part, other.is_left) == (region.part, region.is_left))?;
        same.bones.iter().copied().find(|other| name(body, usize::from(*other)) == name(own, bone)).map(u32::from)
    };
    let bones = own.bones.iter().enumerate().map(|(at, bone)| {
        let joint = bone.joint as usize;
        let (above, stiff) = known.get(joint).copied().flatten().unwrap_or(first);
        let to = if above == joint { soft_one(at).unwrap_or(stiff) } else { stiff };
        let place = |joint: usize| rest.get(joint).copied().unwrap_or(Affine3A::IDENTITY);
        (to, body.bones[to as usize].bind.inverse() * place(above).inverse() * place(joint) * bone.bind)
    });
    let bones: Vec<_> = bones.collect();
    bones.iter().all(|(_, before)| before.is_finite()).then_some(bones)
}

fn matrix_of(rows: [[f32; 4]; 3]) -> Affine3A {
    let [x, y, z] = rows.map(Vec4::from);
    let turn = glam::Mat3A::from_cols(x.truncate().into(), y.truncate().into(), z.truncate().into()).transpose();
    Affine3A { matrix3: turn, translation: glam::Vec3A::new(x.w, y.w, z.w) }
}

impl Extractor3D {
    /// What is wrong with the clothes in the world, one sentence for each garment that can't be worn.
    pub fn garment_faults(&self) -> Vec<String> {
        self.clothes.faults.values().cloned().collect()
    }

    /// The [`Garment3D`] that a [`pick`](Self::pick) hit, on the entity that [`entity_at`](Self::entity_at) says. `None` for the body
    /// itself and for everything that nobody wears.
    pub fn garment_at(&self, pick: &Pick3D) -> Option<ComponentId> {
        let slot = self.trunk(pick.instance)?;
        let is_there = slot.component.owner.index() as u32 == pick.entity && matches!(slot.shape, Shape::Garment(_));
        is_there.then_some(slot.component)
    }

    /// The slot with the model of a figure, whose pose the garments and the hair of its entity go by.
    pub(super) fn figure_of(&self, owner: EntityId) -> Option<usize> {
        let mut at = self.heads.get(owner.index()).copied().unwrap_or(NONE);
        let mut found = None;
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            if slot.component.owner == owner && matches!(slot.shape, Shape::Mesh(_)) {
                if slot.run.is_some() {
                    return Some(at as usize);
                }
                found = Some(at as usize);
            }
            at = slot.next;
        }
        found
    }

    /// Draws everything that a figure wears. Its own model has been visited already. One that is taken off keeps its model, so that it
    /// is there when somebody puts it on again.
    pub(super) fn dress(&mut self, walk: &Walk, entity: &Entity, body: &Mesh3D, matrix: Affine3, shown: bool) -> bool {
        let Some(files) = walk.world.resources.get::<Garments3D>() else { return false };
        let on: Vec<ComponentId> = worn(walk.world, entity).map(|(id, ..)| id).collect();
        let mut drawn = false;
        for info in entity.component_infos().filter(|info| info.type_id == TypeId::of::<Garment3D>()) {
            let Some(own) = walk.world.component::<Garment3D>(info.id) else { continue };
            let Some(file) = files.get(&own.garment) else {
                let missing = !own.garment.is_empty();
                self.clothes.note(info.id, missing.then(|| format!("{} doesn't wear {}, because the project has no such garment", entity.name, own.garment.as_str())));
                continue;
            };
            let was_worn = self.is_worn(info.id);
            let at = self.slot(
                info.id,
                |shape| matches!(shape, Shape::Garment(old) if old.is(own, file, body)),
                || Shape::Garment(Box::new(Garment::new(own, file, body))),
            );
            let is_on = shown && on.contains(&info.id);
            let place = if is_on { self.place_on(walk, entity, at, body, file) } else { None };
            let matrix = place.map_or(matrix, |place| matrix * Affine3::from(place));
            self.instance(walk, entity, at, matrix, is_on && place.is_some());
            if self.is_worn(info.id) != was_worn {
                // The figure and the garments before this one were written while it covered something else, and a figure that
                // stands still isn't looked at again.
                self.visits.next_time(info.id.owner);
            }
            drawn = true;
        }
        drawn
    }

    /// Where a garment is on its figure: with the figure if it has bones, and with one of its bones if it is stiff. `None` if it can't be
    /// worn, or not yet.
    fn place_on(&mut self, walk: &Walk, entity: &Entity, at: usize, body: &Mesh3D, file: &GarmentFile) -> Option<Affine3A> {
        let id = self.slots[at].as_ref()?.component;
        let rig = |at: usize| Some(self.meshes.get(self.slots[at].as_ref()?.mesh?).1?.mesh.rig().cloned());
        let own = rig(at)?;
        let figure = self.figure_of(id.owner)?;
        let whose = rig(figure)?;
        let start = self.slots[figure].as_ref()?.run.as_ref().map(|run| run.start as usize);
        let lacks = |what: &str| Some(format!("{} doesn't wear {}, because {what}", entity.name, file.model.as_str()));
        let (place, fault) = match (whose, own) {
            (None, _) => (None, lacks("its own model has no bones")),
            (Some(whose), Some(own)) => match self.clothes.way(&whose, &own) {
                Some(_) => (Some(Affine3A::IDENTITY), None),
                None => (None, lacks("their models have no bone with the same name")),
            },
            (Some(whose), None) => {
                let anatomy = walk.world.resources.get::<Rigs3D>().and_then(|rigs| rigs.anatomy(&body.asset));
                let joint = match anatomy {
                    Some(anatomy) => crate::rig3d::joint_of(&file.bone, &whose, anatomy),
                    None => whose.joints.iter().position(|joint| joint.name == file.bone).map(|joint| joint as u32),
                };
                match joint.and_then(|joint| whose.bones.iter().position(|bone| bone.joint == joint)) {
                    // Without a pose the figure is at rest, and the garment lies as it was made.
                    Some(bone) => (Some(start.map_or(Affine3A::IDENTITY, |start| matrix_of(self.instances[start + 1 + bone].world))), None),
                    None if file.bone.is_empty() => (None, lacks("it has no bones and its file names no `bone` to go with")),
                    // The skinned mesh can be drawn before the rig's anatomy is provided. A role may resolve to a
                    // differently named joint once the mapping is available.
                    None if anatomy.is_none() && !whose.bones.is_empty() && Role::of_id(&file.bone).is_some() => (None, None),
                    None => (None, lacks(&format!("the figure has no bone `{}`", file.bone))),
                }
            }
        };
        self.clothes.note(id, fault);
        place
    }

    /// The bones of a garment in the pose of its figure, in room that has to be given back. `None` for everything else, and for a figure
    /// at rest.
    pub(super) fn bones_on_figure(&mut self, at: usize) -> Option<Vec<Affine3A>> {
        let slot = self.slots[at].as_ref().filter(|slot| matches!(slot.shape, Shape::Garment(_)))?;
        let own = self.meshes.get(slot.mesh?).1?.mesh.rig()?.clone();
        let figure = self.slots[self.figure_of(slot.component.owner)?].as_ref()?;
        let whose = self.meshes.get(figure.mesh?).1?.mesh.rig()?.clone();
        let start = figure.run.as_ref()?.start as usize + 1;
        let way = self.clothes.way(&whose, &own)?;
        let mut places = std::mem::take(&mut self.clothes.places);
        places.clear();
        places.extend(way.iter().map(|(bone, before)| matrix_of(self.instances[start + *bone as usize].world) * *before));
        Some(places)
    }
}

//! Which figures have strands of hair, see [`Hair3D`], and which bones the strands follow.
//!
//! An instance with strands says in its flags which of its material slots has the hair cards. A view that shows the strands leaves
//! those triangles out, and the cards still throw the shadow.

use super::*;
use crate::components3d::{Animator3D, Hair3D, HairRegion3D};
use crate::render3d::hair::{Groom, Hair, HairPart, HairStyle};

/// The slot of the cards, and one more, has six bits in the flags.
const CARDS: u32 = 63 << INSTANCE_STRANDS_SHIFT;
/// Grooms and meshes that nobody shows any more are forgotten when there are so many.
const MOST_FITS: usize = 32;

/// Why the hair of a figure isn't as its [`Hair3D`] says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HairFault {
    /// The `.groom` file.
    pub path: AssetPath,
    /// One sentence without a full stop.
    pub message: String,
    /// The file itself can't be read. Otherwise it doesn't fit the model.
    pub is_unreadable: bool,
}

/// A resource of a world: the hair of single figures in place of the style in their `.groom` file, while an editor changes it, or after a
/// haircut in a game. The figure is the entity with the [`Hair3D`]. A style that was made for another groom changes nothing.
#[derive(Clone, Debug, Default)]
pub struct HairStyles3D(pub HashMap<EntityId, Arc<HairStyle>>);

/// How a groom sits on a mesh.
pub(super) struct Fit {
    mesh: (MeshHandle, u32),
    groom: Arc<Groom>,
    /// The flags of the instance, and for each bone of the groom that of the mesh. `None` if the mesh has none of them.
    is: Option<(u32, Vec<u32>)>,
    /// What doesn't fit.
    pub fault: Option<HairFault>,
}

#[derive(Default)]
pub(super) struct Hairs {
    /// The components that are switched on.
    pub listed: Vec<ComponentId>,
    pub fits: Vec<Fit>,
    /// Instances whose flags name a slot.
    dressed: Vec<u32>,
    pub out: Vec<Hair>,
    /// How many grooms of the scene are still being read.
    pub to_come: usize,
    /// The figures that are seen with their cards, and why, which the log says once.
    waiting: Vec<(ComponentId, &'static str)>,
}

impl Fit {
    /// `path` and `name` are those of the file and of the figure.
    fn new(mesh: (MeshHandle, u32), ready: &ReadyMesh3D, groom: &Arc<Groom>, path: &AssetPath, name: &str) -> Self {
        let find = |rig: &crate::render3d::nanite::mesh3d::rig::Rig| {
            let number = |name: &String| rig.bones.iter().position(|bone| rig.joints.get(bone.joint as usize).is_some_and(|joint| joint.name == *name));
            let bones: Vec<_> = groom.bones.iter().map(number).collect();
            // A figure without a ponytail of its own keeps those strands on its head.
            let first = bones.iter().flatten().next().copied()?;
            Some(bones.into_iter().map(|bone| bone.unwrap_or(first) as u32).collect())
        };
        let bones = ready.mesh.rig().and_then(|rig| find(rig));
        let slot = ready.slots.iter().position(|name| *name == groom.slot).filter(|slot| *slot < 63);
        let flags = slot.map_or(0, |slot| (slot as u32 + 1) << INSTANCE_STRANDS_SHIFT);
        let fault = if bones.is_none() {
            Some(format!("The hair cards of {name} are drawn, because its model has no bone `{}` for the strands of {}", groom.bones[0], path.as_str()))
        } else if slot.is_none() {
            Some(format!("The strands of {} are drawn together with the own hair of {name}, because its model has no material `{}`", path.as_str(), groom.slot))
        } else {
            None
        };
        let fault = fault.map(|message| HairFault { path: path.clone(), message, is_unreadable: false });
        Self { mesh, groom: groom.clone(), is: bones.map(|bones| (flags, bones)), fault }
    }
}

/// The colors that the hair of a figure has on its cards and where it is painted on the scalp, if it has [`Hair3D`].
pub(super) fn dye_of(entity: &Entity) -> Option<[[f32; 3]; 2]> {
    let hair = entity.enabled_components::<Hair3D>().next()?;
    let (root, tip) = (rgb(hair.color, 1.0), rgb(hair.tip_color, 1.0));
    let dark = if hair.root_darkness.is_nan() { 0.0 } else { hair.root_darkness.clamp(0.0, 1.0) };
    // The roots are a small part of all that is seen of the hair.
    let cards = std::array::from_fn(|part| (root[part] + tip[part]) * 0.5 * (1.0 - 0.15 * dark));
    Some([cards, root.map(|part| part * (1.0 - dark))])
}

/// Which of these colors a material gets, and whether the hair is painted on it. The hair cards have a cutout, and "hair" in their name.
/// Hair is painted on what is called skin, head, face or scalp.
pub(super) fn dye_for(name: &str, own: Option<&ImportedMaterial>, [cards, scalp]: [[f32; 3]; 2]) -> Option<([f32; 3], bool)> {
    let name = name.to_lowercase();
    let has = |all: &[&str]| name.split(|letter: char| !letter.is_alphabetic()).any(|word| all.contains(&word));
    match own {
        Some(own) if own.alpha_cutout > 0.0 => has(&["hair"]).then_some((cards, false)),
        Some(_) => has(&["skin", "head", "face", "scalp"]).then_some((scalp, true)),
        None => None,
    }
}

impl Extractor3D {
    /// What is wrong with the strands of hair in `world`, one for each file that can't be read and each model that it doesn't fit. The
    /// figures keep their hair cards.
    pub fn hair_faults(&self, world: &World) -> Vec<HairFault> {
        let lost = world.resources.get::<LookFiles3D>().into_iter().flat_map(|files| &files.lost_grooms);
        let lost = lost.map(|(path, message)| HairFault { path: path.clone(), message: message.clone(), is_unreadable: true });
        lost.chain(self.hairs.fits.iter().filter_map(|fit| fit.fault.clone())).collect()
    }

    /// The local transform of the strand's two skin weights at the pick. The editor uses its axes for a brush stroke.
    pub fn strand_pose(&self, hit: &Pick3D) -> Option<glam::Affine3A> {
        self.strand_pose_in(hit.instance, hit.strand?)
    }

    /// The same transform for an editor's overlay, without requiring a pointer pick.
    pub fn strand_pose_of(&self, entity: EntityId, strand: crate::render3d::StrandAt) -> Option<glam::Affine3A> {
        self.strand_pose_in(self.figure_of(entity)? as u32, strand)
    }

    fn strand_pose_in(&self, instance: u32, strand: crate::render3d::StrandAt) -> Option<glam::Affine3A> {
        let hair = self.hairs.out.iter().find(|hair| hair.instance == instance)?;
        let figure = self.instances.get(instance as usize)?;
        if figure.pose == 0 || strand.number >= hair.groom.strands() {
            return None;
        }
        let points = hair.groom.points as usize;
        let along = strand.along * (points - 1) as f32;
        let point = (along as usize).min(points - 2);
        let first = strand.number as usize * points + point;
        let matrix = |rows: [[f32; 4]; 3]| {
            let [x, y, z] = rows.map(|row| Vec3::from_slice(&row));
            glam::Affine3A::from_mat3_translation(glam::Mat3::from_cols(x, y, z).transpose(), Vec3::from(rows.map(|row| row[3])))
        };
        let skin = |at: usize| {
            let (pair, share) = hair.groom.bones_of(at);
            let bone = |at: u8| {
                let name = *hair.bones.get(usize::from(at))?;
                let pose = self.instances.get(figure.pose as usize)?;
                self.instances.get((figure.pose + 1 + name.min(pose.user)) as usize)
            };
            let (a, b) = (bone(pair[0])?, bone(pair[1])?);
            Some((matrix(a.world), matrix(b.world), share))
        };
        let blend = |a: glam::Affine3A, b: glam::Affine3A, share: f32| glam::Affine3A {
            matrix3: a.matrix3 * (1.0 - share) + b.matrix3 * share,
            translation: a.translation.lerp(b.translation, share),
        };
        let (a, b, at) = skin(first)?;
        let (c, d, after) = skin(first + 1)?;
        let bones = blend(blend(a, b, at), blend(c, d, after), (along - point as f32).min(1.0));
        Some(matrix(figure.world) * bones)
    }

    /// Has the hair of this frame ready. It comes after all instances and their bones are where they belong.
    pub(super) fn dress_hair(&mut self, world: &World) {
        let mut hairs = std::mem::take(&mut self.hairs);
        hairs.out.clear();
        let mut dressed = Vec::with_capacity(hairs.listed.len());
        let files = world.resources.get::<LookFiles3D>();
        let styles = world.resources.get::<HairStyles3D>();
        hairs.to_come = files.map_or(0, |files| files.grooms_to_come);
        let name_of = |id: &ComponentId| world.entity(id.owner).map_or("", |entity| &entity.name);
        let mut waiting: Vec<(ComponentId, &'static str)> = vec![];
        for id in &hairs.listed {
            let Some(hair) = world.component::<Hair3D>(*id) else { continue };
            let Some(groom) = files.and_then(|files| files.groom(&hair.groom)) else {
                // Nobody sees what is behind a cover, and browsers always draw the cards.
                let is_seen = !self.covered && !hair.groom.is_empty() && cfg!(not(target_arch = "wasm32"));
                if is_seen && let Some(why) = files.map_or(Some("hasn't been requested"), |files| files.awaits_groom(&hair.groom)) {
                    if !hairs.waiting.contains(&(*id, why)) {
                        crate::core::log_info!("The hair cards of {} are drawn for now, because {} {why}.", name_of(id), hair.groom.as_str());
                    }
                    waiting.push((*id, why));
                }
                continue;
            };
            // Its model stands on the same entity.
            let Some(at) = self.figure_of(id.owner).map(|at| at as u32) else { continue };
            let Some(slot) = self.slots[at as usize].as_ref() else { continue };
            let Some(mesh) = slot.mesh else { continue };
            let (version, Some(ready)) = self.meshes.get(mesh) else { continue };
            if slot.run.is_none() {
                if ready.mesh.rig().is_some_and(|rig| !rig.bones.is_empty()) && world.get::<crate::components3d::Animator3D>(id.owner).is_none() {
                    let visible = self.instances[at as usize].flags & INSTANCE_VISIBLE != 0 && !self.covered && cfg!(not(target_arch = "wasm32"));
                    let warning = (*id, "it has no Animator3D, so its bones have no pose");
                    let warned = hairs.waiting.contains(&warning);
                    if visible && !warned {
                        crate::core::log_warning!("The hair cards of {} are drawn, because {}.", name_of(id), warning.1);
                    }
                    if visible || warned {
                        waiting.push(warning);
                    }
                }
                continue;
            }
            let key = (mesh, version);
            let known = hairs.fits.iter().position(|fit| fit.mesh == key && Arc::ptr_eq(&fit.groom, &groom));
            let known = known.unwrap_or_else(|| {
                if hairs.fits.len() >= MOST_FITS {
                    hairs.fits.clear();
                }
                let name = world.entity(id.owner).map_or("", |entity| &entity.name);
                let fit = Fit::new(key, ready, &groom, &hair.groom, name);
                if let Some(fault) = &fit.fault {
                    crate::core::log_warning!("{}.", fault.message);
                }
                hairs.fits.push(fit);
                hairs.fits.len() - 1
            });
            let Some((flags, bones)) = &hairs.fits[known].is else { continue };
            let now = self.instances[at as usize];
            let is_plant = now.flags & INSTANCE_SWAYS != 0;
            let needs_animator = now.flags != 0 && now.pose == 0 && world.get::<Animator3D>(id.owner).is_none();
            if is_plant || needs_animator {
                let why = if is_plant { "its model sways as a plant" } else { "it has no Animator3D, so its bones have no pose" };
                if !hairs.waiting.contains(&(*id, why)) {
                    crate::core::log_warning!("The hair cards of {} are drawn, because {why}.", name_of(id));
                }
                waiting.push((*id, why));
            } else if now.pose != 0 && hairs.waiting.iter().any(|(known, _)| known == id) {
                crate::core::log_info!("{} has strands of hair now.", name_of(id));
            }
            if is_plant {
                continue;
            }
            self.write(at as usize, GpuInstance { flags: now.flags & !CARDS | flags, ..now });
            dressed.push(at);
            hairs.out.push(Hair {
                style: styles.and_then(|styles| styles.0.get(&id.owner)).or(groom.style.as_ref()).cloned(),
                groom,
                instance: at,
                bones: bones.clone(),
                root: rgb(hair.color, 1.0),
                tip: rgb(hair.tip_color, 1.0),
                root_darkness: hair.root_darkness,
                variation: hair.variation,
                thickness: hair.thickness * 0.001,
                tip_thickness: hair.tip_thickness * 0.001,
                density: hair.density,
                length: hair.length,
                clumping: hair.clumping,
                wave: hair.wave,
                wave_length: hair.wave_length,
                frizz: hair.frizz,
                regions: [hair.fringe, hair.crown, hair.sides, hair.nape, hair.tail].map(|HairRegion3D { density, length }| HairPart { density, length }),
                gloss: hair.gloss,
            });
        }
        for at in std::mem::replace(&mut hairs.dressed, dressed) {
            if hairs.dressed.contains(&at) {
                continue;
            }
            // Somebody else may have the place by now. The bits of what sways say something else.
            let now = self.instances[at as usize];
            if now.flags & INSTANCE_SWAYS == 0 {
                self.write(at as usize, GpuInstance { flags: now.flags & !CARDS, ..now });
            }
        }
        hairs.waiting = waiting;
        self.hairs = hairs;
    }
}

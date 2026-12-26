//! Changes the [`RigFile`] of a model step by step, as an editor does. All it needs is the rig, so the same steps work without a
//! window.

use std::sync::Arc;

use horizon_motion::{MappedBy, Mapping, MappingState, Role, mirrored};

use super::{ColliderEdit, LARGEST, LimitEdit, RigFile, WIDEST, joint_of, key_of};
use crate::assets3d::AssetPath;
use crate::components3d::{Anatomy, RagdollShape, preview_rig, ragdoll_shapes};
use crate::physics3d::Bend3D;
use crate::render3d::nanite::mesh3d::rig::Rig;
use crate::scene::World;

/// Steps that can be undone.
const MOST_STEPS: usize = 80;

/// Why something can't be changed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RigEditError {
    #[error("The model has several bones named {0}, so the rig file can't say which one is meant.")]
    SameName(String),
    #[error("The model has no such bone.")]
    NoBone,
    #[error("This bone has no collider of its own. It goes along with the bone above it.")]
    NoCollider,
    #[error("The ragdoll begins at this bone, so there is no joint that could have limits.")]
    NoJoint,
}

/// The rig file of a model while somebody works on it.
#[derive(Clone, Debug)]
pub struct RigEdit {
    rig: Arc<Rig>,
    file: RigFile,
    saved: RigFile,
    undo: Vec<RigFile>,
    redo: Vec<RigFile>,
    /// What it was when somebody took hold of a gizmo or a slider.
    held: Option<RigFile>,
    /// All of these come from the rig and the file.
    anatomy: Arc<Anatomy>,
    shapes: Vec<RagdollShape>,
    fitted: Vec<RagdollShape>,
}

impl RigEdit {
    /// `file` is what lies beside the model, or an empty one with the [`skeleton_hash`](super::skeleton_hash) of the model.
    pub fn new(rig: Arc<Rig>, file: RigFile) -> Self {
        let anatomy = Arc::new(Anatomy::with(&rig, &file));
        let (saved, shapes, fitted) = (file.clone(), vec![], vec![]);
        let mut edit = Self { rig, file, saved, undo: vec![], redo: vec![], held: None, anatomy, shapes, fitted };
        edit.refresh();
        edit
    }

    fn refresh(&mut self) {
        self.anatomy = Arc::new(Anatomy::with(&self.rig, &self.file));
        self.shapes = ragdoll_shapes(&self.rig, &self.anatomy);
        let bones = RigFile { bones: self.file.bones.clone(), ..RigFile::default() };
        self.fitted = ragdoll_shapes(&self.rig, &Anatomy::with(&self.rig, &bones));
    }

    pub fn file(&self) -> &RigFile {
        &self.file
    }

    /// Which bone was taken for what, and why.
    pub fn mapping(&self) -> &Mapping {
        &self.anatomy.mapping
    }

    pub fn anatomy(&self) -> &Arc<Anatomy> {
        &self.anatomy
    }

    /// The colliders as they are now.
    pub fn shapes(&self) -> &[RagdollShape] {
        &self.shapes
    }

    /// The collider that the engine would give this bone, for whoever wants to go back to it.
    pub fn fitted(&self, joint: u32) -> Option<&RagdollShape> {
        self.fitted.iter().find(|shape| shape.joint == joint)
    }

    /// Whether somebody changed the collider or the joint of this bone.
    pub fn is_edited(&self, joint: u32) -> bool {
        self.anatomy.colliders.contains_key(&joint) || self.anatomy.limits.contains_key(&joint)
    }

    /// Lets IK and ragdolls in a world go by it. Call it again after every change.
    pub fn show(&self, world: &mut World, asset: &AssetPath) {
        preview_rig(world, asset, Some(self.anatomy.clone()));
    }

    /// The model was imported again and may have other bones now.
    pub fn set_rig(&mut self, rig: Arc<Rig>) {
        self.rig = rig;
        self.refresh();
    }

    // ---- Bone mapping

    /// Says that a joint is this humanoid bone, or that there is none. With `mirror` the same goes for the joint and the bone
    /// on the other side, unless the engine knows that one by its name.
    ///
    /// # Errors
    /// If the file couldn't name the joint. Nothing changes then.
    pub fn map(&mut self, role: Role, joint: Option<usize>, mirror: bool) -> Result<(), RigEditError> {
        let name = joint.map_or(Ok(String::new()), |joint| self.name_of(joint))?;
        let other = role.mirrored().filter(|other| mirror && self.mapping().by.get(other) != Some(&MappedBy::Name));
        let other = other.and_then(|role| {
            let name = match joint {
                Some(joint) => self.name_of(mirrored(&self.rig, joint)?).ok()?,
                None => String::new(),
            };
            Some((role, name))
        });
        self.change(|file| {
            for (role, name) in [Some((role, name)), other].into_iter().flatten() {
                // A joint is one bone only.
                file.bones.retain(|_, other| other.is_empty() || *other != name);
                file.bones.insert(role, name);
            }
        });
        Ok(())
    }

    /// Says that these bones are right as the engine found them.
    ///
    /// # Errors
    /// If the file couldn't name one of them. Nothing changes then.
    pub fn confirm(&mut self, roles: &[Role]) -> Result<(), RigEditError> {
        let found = roles.iter().filter_map(|role| Some((*role, self.mapping().body.get(*role)?)));
        let named: Vec<_> = found.map(|(role, joint)| Ok((role, self.name_of(joint)?))).collect::<Result<_, _>>()?;
        self.change(|file| file.bones.extend(named));
        Ok(())
    }

    /// The bones that somebody should look at, or that are missing.
    pub fn to_review(&self) -> Vec<Role> {
        let wanted = |role: &Role| matches!(self.mapping().state(*role), MappingState::NeedsReview | MappingState::Missing);
        Role::all().filter(wanted).collect()
    }

    /// Forgets all that was mapped by hand.
    pub fn map_again(&mut self) {
        self.change(|file| file.bones.clear());
    }

    fn name_of(&self, joint: usize) -> Result<String, RigEditError> {
        let name = &self.rig.joints.get(joint).ok_or(RigEditError::NoBone)?.name;
        let same = self.rig.joints.iter().filter(|other| other.name == *name).count();
        if same > 1 || name.is_empty() { Err(RigEditError::SameName(name.clone())) } else { Ok(name.clone()) }
    }

    // ---- Ragdoll

    /// Gives a collider another size. What `size` doesn't have stays as it is. With `mirror` the other side gets the same.
    ///
    /// # Errors
    /// If the joint has no collider. Nothing changes then.
    pub fn resize(&mut self, joint: u32, size: ColliderEdit, mirror: bool) -> Result<(), RigEditError> {
        let sound = |size: Option<f32>| size.filter(|size| size.is_finite()).map(|size| size.clamp(0.001, LARGEST));
        let size = ColliderEdit { radius: sound(size.radius), height: sound(size.height) };
        let joints = self.with_other_side(joint, mirror)?;
        let edits = joints.into_iter().map(|(joint, key)| {
            let before = self.anatomy.colliders.get(&joint).copied().unwrap_or_default();
            let edit = ColliderEdit { radius: size.radius.or(before.radius), height: size.height.or(before.height) };
            (joint, key, edit)
        });
        let edits: Vec<_> = edits.collect();
        let (rig, anatomy) = (self.rig.clone(), self.anatomy.clone());
        self.change(|file| {
            for (joint, key, edit) in edits {
                file.colliders.retain(|key, _| joint_of(key, &rig, &anatomy) != Some(joint));
                file.colliders.insert(key, edit);
            }
        });
        Ok(())
    }

    /// Lets a joint bend further or less, in degrees. Knees and elbows take `min` and `max`, all others `swing`, and what
    /// doesn't belong to the joint is left out.
    ///
    /// # Errors
    /// If the ragdoll has no such joint. Nothing changes then.
    pub fn limit(&mut self, joint: u32, limit: LimitEdit, mirror: bool) -> Result<(), RigEditError> {
        let joints = self.with_other_side(joint, mirror)?;
        let shape = |joint: u32| self.shapes.iter().find(|shape| shape.joint == joint);
        let sound = |angle: Option<f32>, least: f32| angle.filter(|angle| angle.is_finite()).map(|angle| angle.clamp(least, WIDEST));
        let mut edits = vec![];
        for (joint, key) in joints {
            let edit = match shape(joint).and_then(|shape| shape.limit).ok_or(RigEditError::NoJoint)? {
                Bend3D::Hinge { from, to, .. } => {
                    let before = self.anatomy.limits.get(&joint).copied().unwrap_or_default();
                    let (mut min, mut max) = (sound(limit.min, -WIDEST).or(before.min), sound(limit.max, -WIDEST).or(before.max));
                    // The one that somebody pulls stops one degree before the other.
                    let (least, most) = (min.unwrap_or(from.to_degrees()), max.unwrap_or(to.to_degrees()));
                    if least > most - 1.0 {
                        if limit.min.is_some() { min = Some(most - 1.0) } else { max = Some(least + 1.0) }
                    }
                    LimitEdit { min, max, swing: None }
                }
                Bend3D::Ball { .. } => LimitEdit { swing: sound(limit.swing, 1.0), ..LimitEdit::default() },
            };
            if edit != LimitEdit::default() {
                edits.push((joint, key, edit));
            }
        }
        let (rig, anatomy) = (self.rig.clone(), self.anatomy.clone());
        self.change(|file| {
            for (joint, key, edit) in edits {
                file.limits.retain(|key, _| joint_of(key, &rig, &anatomy) != Some(joint));
                file.limits.insert(key, edit);
            }
        });
        Ok(())
    }

    /// Gives the collider and the joint of a bone back what the engine found.
    ///
    /// # Errors
    /// If the joint has no collider.
    pub fn reset(&mut self, joint: u32, mirror: bool) -> Result<(), RigEditError> {
        let joints: Vec<u32> = self.with_other_side(joint, mirror)?.into_iter().map(|(joint, _)| joint).collect();
        let (rig, anatomy) = (self.rig.clone(), self.anatomy.clone());
        let stays = |key: &String| joint_of(key, &rig, &anatomy).is_none_or(|joint| !joints.contains(&joint));
        self.change(|file| {
            file.colliders.retain(|key, _| stays(key));
            file.limits.retain(|key, _| stays(key));
        });
        Ok(())
    }

    /// A joint with a collider, and the one on the other side if it has one too, each with its key in the file.
    fn with_other_side(&self, joint: u32, mirror: bool) -> Result<Vec<(u32, String)>, RigEditError> {
        let has_shape = |joint: &u32| self.shapes.iter().any(|shape| shape.joint == *joint);
        let key = |joint: u32| key_of(joint, &self.rig, &self.anatomy);
        if !has_shape(&joint) {
            return Err(RigEditError::NoCollider);
        }
        let name = || RigEditError::SameName(self.rig.joints[joint as usize].name.clone());
        let mut joints = vec![(joint, key(joint).ok_or_else(name)?)];
        let other = || match self.mapping().role_of(joint as usize) {
            Some(role) => self.anatomy.joint(role.mirrored()?),
            None => mirrored(&self.rig, joint as usize),
        };
        let other = if mirror { other().map(|other| other as u32).filter(has_shape) } else { None };
        joints.extend(other.and_then(|other| Some((other, key(other)?))));
        Ok(joints)
    }

    // ---- Undo and saving

    /// Somebody took hold of a gizmo or a slider. All that changes until [`let_go`](Self::let_go) is one step of undo.
    pub fn grab(&mut self) {
        if self.held.is_none() {
            self.held = Some(self.file.clone());
        }
    }

    pub fn let_go(&mut self) {
        if let Some(before) = self.held.take().filter(|before| *before != self.file) {
            self.remember(before);
        }
    }

    /// Gives up what was dragged, for Esc.
    pub fn cancel(&mut self) {
        if let Some(before) = self.held.take() {
            self.file = before;
            self.refresh();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.held.as_ref().is_some_and(|held| *held != self.file)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        self.let_go();
        if let Some(before) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.file, before));
            self.refresh();
        }
    }

    pub fn redo(&mut self) {
        self.let_go();
        if let Some(after) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.file, after));
            self.refresh();
        }
    }

    /// Whether there is something that isn't in the file on the disk.
    pub fn is_changed(&self) -> bool {
        self.file != self.saved
    }

    /// What has to be written beside the model. `None` if nothing is different from what the engine finds, so the file can go.
    ///
    /// # Errors
    /// If it can't be written as HIDL, which a name with odd characters may bring about.
    pub fn text(&self) -> Result<Option<String>, String> {
        if self.file.is_empty() { Ok(None) } else { self.file.write().map(Some) }
    }

    /// That text is on the disk now.
    pub fn was_saved(&mut self) {
        self.saved = self.file.clone();
    }

    /// Another program wrote the file. It is one step that can be undone, like any other.
    pub fn take(&mut self, file: RigFile) {
        self.let_go();
        self.saved = file.clone();
        self.change(|now| *now = file);
    }

    fn change(&mut self, change: impl FnOnce(&mut RigFile)) {
        let before = self.file.clone();
        change(&mut self.file);
        if self.file == before {
            return;
        }
        if self.held.is_none() {
            self.remember(before);
        }
        self.refresh();
    }

    fn remember(&mut self, before: RigFile) {
        if self.undo.len() >= MOST_STEPS {
            self.undo.remove(0);
        }
        self.undo.push(before);
        self.redo.clear();
    }
}

//! What cameras do beside showing what is in front of them: the view goes from one to another, and one keeps looking at
//! something.

use glam::{Affine3, Mat3, Quat, Vec3};
use horizon_motion::Role;
use serde::{Deserialize, Serialize};

use super::{Animator3D, Camera3D, Mesh3D, Rigs3D, behind_the_pivot, bone_place, place};
use crate::nature::turns;
use crate::render3d::{Camera, Projection3D};
use crate::scene::{Component, Context, EntityId, World};

/// Shares of a way between two cameras from which on a view that is suddenly at its end didn't jump.
const ALMOST_THERE: f32 = 0.9;

/// The entity through whose camera a world is seen: the first one that is `active`, on an entity that is switched on. An
/// [`Extractor3D`](crate::scene3d::Extractor3D) finds the same without looking through all of them.
pub(crate) fn active_camera(world: &World) -> Option<EntityId> {
    let cameras = world.iter().filter(|(_, entity)| entity.enabled_components::<Camera3D>().next().is_some_and(|camera| camera.active));
    cameras.map(|(id, _)| id).find(|id| world.hierarchy_enabled(*id))
}

/// What a camera shows: where it stands, how it is turned, and what it is like.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenView3D {
    pub position: Vec3,
    pub rotation: Quat,
    pub camera: Camera3D,
}

impl SeenView3D {
    /// Of the camera on an entity, at the end of its [`SpringArm3D`](super::SpringArm3D) if it has one.
    pub fn of(world: &World, id: EntityId, interpolation: f32) -> Option<Self> {
        let camera = world.get::<Camera3D>(id)?.clone();
        let (_, rotation, position) = world.interpolated_matrix(id, interpolation)?.to_scale_rotation_translation();
        let position = position + behind_the_pivot(world, id, interpolation);
        Some(Self { position, rotation: rotation.normalize(), camera })
    }

    /// As the renderer takes it.
    pub fn as_drawn(&self) -> Camera {
        Camera { position: self.position, rotation: self.rotation, projection: self.camera.projection(), near: self.camera.near }
    }

    /// `share` of the way from here to `to`. A curve that goes beyond its ends does so here as well.
    pub fn toward(&self, to: &Self, share: f32) -> Self {
        let way = |of: fn(&Camera3D) -> f32| of(&self.camera) + (of(&to.camera) - of(&self.camera)) * share;
        let portion = |of: fn(&Camera3D) -> f32| way(of).clamp(0.0, 1.0);
        // What has no value in between is that of the nearer end.
        let mut camera = if share < 0.5 { self.camera.clone() } else { to.camera.clone() };
        let angle = |camera: &Camera3D| match camera.projection() {
            Projection3D::Perspective { fov } => Some(fov),
            _ => None,
        };
        match (angle(&self.camera), angle(&to.camera)) {
            (Some(before), Some(after)) => {
                (camera.focal_length, camera.fov) = (None, (before + (after - before) * share).clamp(0.1, 179.0));
            }
            (None, None) => camera.height = way(|camera| camera.height).max(1e-3),
            _ => {}
        }
        camera.near = way(|camera| camera.near).max(1e-4);
        // The blur goes with the size of the opening, and none at all is the smallest.
        let opening = |camera: &Camera3D| camera.aperture.filter(|number| *number > 0.0).map_or(0.0, |number| 1.0 / number);
        let (before, after) = (opening(&self.camera), opening(&to.camera));
        let open = before + (after - before) * share;
        camera.aperture = (open > 1e-3).then(|| 1.0 / open);
        camera.focus_distance = match (before > 0.0, after > 0.0) {
            (true, false) => self.camera.focus_distance,
            (false, true) => to.camera.focus_distance,
            _ => way(|camera| camera.focus_distance).max(0.01),
        };
        camera.motion_blur = portion(|camera| camera.motion_blur);
        camera.vignette = portion(|camera| camera.vignette);
        camera.chromatic_aberration = portion(|camera| camera.chromatic_aberration);
        camera.lens_dirt_intensity = portion(|camera| camera.lens_dirt_intensity);
        let rotation = self.rotation.slerp(to.rotation, share).normalize();
        Self { position: self.position.lerp(to.position, share), rotation, camera }
    }
}

/// The way of the view from one camera to another. As long as it is among the resources of a world, whoever looks through
/// the camera of the world sees what lies between the two. Whoever puts it there moves it on and takes it away.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraFade3D {
    /// The entity whose camera it comes from. That one may still move. None in the middle of another fade.
    pub from: Option<EntityId>,
    /// What is shown at its beginning if there is no such camera, or none any more.
    pub view: SeenView3D,
    /// The entity whose camera it goes to. For any other one that is active it does nothing.
    pub to: EntityId,
    /// How much of the way was done one tick ago, and how much is now. A curve may go beyond 0 and 1 for a while.
    pub share: [f32; 2],
}

impl CameraFade3D {
    /// The one that goes to the camera of `id`.
    pub(crate) fn running(world: &World, id: EntityId) -> Option<&Self> {
        world.resources.get::<Self>().filter(|fade| fade.to == id)
    }

    fn share_at(&self, interpolation: f32) -> f32 {
        self.share[0] + (self.share[1] - self.share[0]) * interpolation
    }

    /// What is seen when the camera of `id` is the active one: what it shows, or what lies on the way to it.
    pub fn shown(world: &World, id: EntityId, interpolation: f32) -> Option<SeenView3D> {
        let to = SeenView3D::of(world, id, interpolation)?;
        let Some(fade) = Self::running(world, id) else { return Some(to) };
        let share = fade.share_at(interpolation);
        let from = fade.from.and_then(|from| SeenView3D::of(world, from, interpolation));
        Some(from.as_ref().unwrap_or(&fade.view).toward(&to, share))
    }

    /// How much of the way to the camera of `id` is done. All of it without a fade.
    pub(crate) fn share_of(world: &World, id: EntityId, interpolation: f32) -> f32 {
        Self::running(world, id).map_or(1.0, |fade| fade.share_at(interpolation))
    }
}

/// Whether the view of one camera jumps, with this much of the way to it done in one frame and that much in the next.
pub(crate) fn jumps(before: f32, now: f32) -> bool {
    before < ALMOST_THERE && now >= 1.0
}

/// What a camera looks at.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum CameraAim3D {
    /// A place in the world.
    Place(Vec3),
    /// An entity wherever it goes, and its head if its model has one.
    Entity(EntityId),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct Aimed {
    camera: EntityId,
    at: CameraAim3D,
    /// Whether it has yet to turn there for the first time.
    new: bool,
}

/// The cameras that keep looking at something. They turn there at the end of every tick, once everything has moved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraAims3D(Vec<Aimed>);

impl CameraAims3D {
    /// From now on the camera of an entity looks at this. With `None` it stays as it is then.
    pub fn look_at(&mut self, camera: EntityId, at: Option<CameraAim3D>) {
        let known = self.0.iter().position(|aimed| aimed.camera == camera);
        match (known, at) {
            (Some(known), Some(at)) => {
                let aimed = &mut self.0[known];
                // Asked again in every tick with a place that moves it only follows.
                aimed.at = at;
            }
            (None, Some(at)) => self.0.push(Aimed { camera, at, new: true }),
            (Some(known), None) => drop(self.0.remove(known)),
            (None, None) => {}
        }
    }

    pub fn of(&self, camera: EntityId) -> Option<CameraAim3D> {
        self.0.iter().find(|aimed| aimed.camera == camera).map(|aimed| aimed.at)
    }

    fn tick(world: &mut World, _: f32) {
        let Some(aims) = world.resources.get_mut::<Self>().filter(|aims| !aims.0.is_empty()) else { return };
        let mut all = std::mem::take(&mut aims.0);
        all.retain_mut(|aimed| {
            if world.get::<Camera3D>(aimed.camera).is_none() {
                return false;
            }
            // It looks where the entity was when that is gone.
            let Some(at) = aimed.at.place(world) else { return false };
            turn(world, aimed.camera, at);
            if std::mem::take(&mut aimed.new) {
                world.snap(aimed.camera);
            }
            true
        });
        if let Some(aims) = world.resources.get_mut::<Self>() {
            aims.0 = all;
        }
    }
}

impl CameraAim3D {
    fn place(self, world: &World) -> Option<Vec3> {
        let place = match self {
            Self::Place(place) => Some(place),
            Self::Entity(id) => head(world, id).or_else(|| Some(Vec3::from(world.world_matrix(id)?.translation))),
        };
        place.filter(|place| place.is_finite())
    }
}

/// Where the head of an entity is now, if it or something below it is a model with one.
fn head(world: &World, id: EntityId) -> Option<Vec3> {
    let mut level = vec![id];
    let model = loop {
        let is_it = |id: &&EntityId| world.get::<Animator3D>(**id).is_some() && world.get::<Mesh3D>(**id).is_some();
        if let Some(found) = level.iter().find(is_it) {
            break *found;
        }
        level = level.iter().flat_map(|id| world.children_of(*id).unwrap_or_default()).copied().collect();
        if level.is_empty() {
            return None;
        }
    };
    let (rigs, asset) = (world.resources.get::<Rigs3D>()?, &world.get::<Mesh3D>(model)?.asset);
    let (rig, joint) = (rigs.get(asset)?, rigs.anatomy(asset)?.joint(Role::Head)?);
    let (at, _) = bone_place(rig, world.get::<Animator3D>(model), &rig.joints.get(joint)?.name)?;
    Some(world.world_matrix(model)?.transform_point3(at))
}

/// Turns the entity of a camera so that a place in the world is in the middle of its view, upright.
fn turn(world: &mut World, id: EntityId, at: Vec3) {
    let Some(matrix) = world.world_matrix(id) else { return };
    let (scale, is, position) = matrix.to_scale_rotation_translation();
    let eye = position + behind_the_pivot(world, id, 1.0);
    let Some(ahead) = (at - eye).try_normalize() else { return };
    // Straight up or down every turn is upright, so it keeps the one it has.
    let right = ahead.cross(Vec3::Y).try_normalize().filter(|_| ahead.y.abs() < 0.9999).unwrap_or_else(|| {
        let right = is * Vec3::X;
        (right - ahead * right.dot(ahead)).try_normalize().unwrap_or(ahead.any_orthonormal_vector())
    });
    let rotation = Quat::from_mat3(&Mat3::from_cols(right, right.cross(ahead), -ahead)).normalize();
    // Asking for the entity to change it counts as a change.
    if rotation.is_finite() && !is.abs_diff_eq(rotation, 1e-6) && !is.abs_diff_eq(-rotation, 1e-6) {
        world.set_world_matrix(id, Affine3::from_scale_rotation_translation(scale, rotation, position));
    }
}

impl Component for Camera3D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        place(ctx);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        ctx.commands.every_fixed::<CameraAims3D>(turns::READERS, CameraAims3D::tick);
        ctx.rest();
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics3d::SpringArm3D;
    use crate::scene::{Spatial, Transform3D};

    const TICK: f32 = 1.0 / 60.0;

    fn eye(world: &mut World, at: Vec3, camera: Camera3D) -> EntityId {
        let id = world.spawn("Eye");
        world.set_spatial(id, Spatial::D3(Transform3D::at(at)));
        world.add(id, camera);
        id
    }

    fn ahead(world: &World, id: EntityId) -> Vec3 {
        world.world_matrix(id).unwrap().transform_vector3(Vec3::NEG_Z).normalize()
    }

    #[test]
    fn halfway_between_two_cameras_everything_is_halfway() {
        let mut world = World::new();
        let wide = Camera3D { fov: 80.0, vignette: 0.4, ..Default::default() };
        let long = Camera3D { focal_length: Some(85.0), aperture: Some(2.0), focus_distance: 3.0, ..Default::default() };
        let (hero, door) = (eye(&mut world, Vec3::ZERO, wide), eye(&mut world, Vec3::X * 10.0, long));
        world.entity_mut(door).unwrap().transform3d_mut().unwrap().rotation = Quat::from_rotation_y(1.0);
        world.capture_transforms();
        let view = SeenView3D::of(&world, hero, 1.0).unwrap();
        world.resources.insert(CameraFade3D { from: Some(hero), view, to: door, share: [0.4, 0.6] });
        let now = CameraFade3D::shown(&world, door, 0.5).unwrap();
        assert!(now.position.distance(Vec3::X * 5.0) < 1e-5, "{now:?}");
        assert!(now.rotation.angle_between(Quat::from_rotation_y(0.5)) < 1e-3, "{now:?}");
        let Projection3D::Perspective { fov: long } = world.get::<Camera3D>(door).unwrap().projection() else { panic!() };
        assert!((now.camera.fov - (80.0 + long) * 0.5).abs() < 1e-3, "{now:?}");
        assert_eq!((now.camera.aperture, now.camera.focus_distance), (Some(4.0), 3.0), "nothing pulls the focus along");
        assert!((now.camera.vignette - 0.2).abs() < 1e-6);
        assert_eq!(CameraFade3D::shown(&world, hero, 0.5).unwrap().position, Vec3::ZERO, "it goes to the other one");
        // Whoever it comes from moves on, and when that one is gone it is the last view that counts.
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::Z * 4.0;
        world.snap(hero);
        assert!((CameraFade3D::shown(&world, door, 0.5).unwrap().position.z - 2.0).abs() < 1e-5);
        world.destroy(hero);
        assert!(CameraFade3D::shown(&world, door, 0.5).unwrap().position.z.abs() < 1e-5);
    }

    #[test]
    fn a_view_that_is_almost_there_does_not_jump() {
        assert!(!jumps(0.95, 1.0) && !jumps(0.3, 0.5) && !jumps(1.0, 1.0) && !jumps(1.05, 0.98));
        assert!(jumps(0.4, 1.0), "somebody cut to its end");
    }

    #[test]
    fn a_camera_keeps_looking_at_what_moves() {
        let mut world = World::new();
        let id = eye(&mut world, Vec3::Y * 2.0, Camera3D::default());
        let hero = world.spawn("Hero");
        world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::new(5.0, 2.0, 0.0))));
        world.fixed_update(TICK);
        assert_eq!(ahead(&world, id), Vec3::NEG_Z, "nobody asked");
        world.resources.get_or_default::<CameraAims3D>().look_at(id, Some(CameraAim3D::Entity(hero)));
        world.fixed_update(TICK);
        assert!(ahead(&world, id).distance(Vec3::X) < 1e-5);
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::new(0.0, 2.0, 7.0);
        world.fixed_update(TICK);
        assert!(ahead(&world, id).distance(Vec3::Z) < 1e-5);
        // Straight down there is no upright, and it isn't NaN either.
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::NEG_Y;
        world.fixed_update(TICK);
        assert!(ahead(&world, id).distance(Vec3::NEG_Y) < 1e-4);
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::new(-9.0, 2.0, 0.0);
        world.fixed_update(TICK);
        world.destroy(hero);
        world.fixed_update(TICK);
        assert!(ahead(&world, id).distance(Vec3::NEG_X) < 1e-5, "it stays as it is");
        assert_eq!(world.resources.get::<CameraAims3D>().unwrap().of(id), None);
    }

    #[test]
    fn a_camera_on_an_arm_looks_from_where_it_stands() {
        let mut world = World::new();
        let pivot = world.spawn("Pivot");
        world.set_spatial(pivot, Spatial::D3(Transform3D::at(Vec3::Y)));
        world.add(pivot, SpringArm3D { length: 4.0, ..Default::default() });
        let id = eye(&mut world, Vec3::ZERO, Camera3D::default());
        world.set_parent(id, Some(pivot)).unwrap();
        world.entity_mut(id).unwrap().transform3d_mut().unwrap().position = Vec3::ZERO;
        let at = Vec3::new(4.0, 1.0, 0.0);
        world.resources.get_or_default::<CameraAims3D>().look_at(id, Some(CameraAim3D::Place(at)));
        world.fixed_update(TICK);
        let want = (at - Vec3::new(0.0, 1.0, 4.0)).normalize();
        assert!(ahead(&world, id).distance(want) < 1e-4, "{}", ahead(&world, id));
        world.resources.get_mut::<CameraAims3D>().unwrap().look_at(id, None);
        world.entity_mut(pivot).unwrap().transform3d_mut().unwrap().position = Vec3::Y * 9.0;
        world.fixed_update(TICK);
        assert!(ahead(&world, id).distance(want) < 1e-4, "it lets go");
    }
}

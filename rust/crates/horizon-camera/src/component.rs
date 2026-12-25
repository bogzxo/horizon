//! Scene component form of [`Camera2DController`], matching C# `Camera2DController : GameComponent`.
//!
//! The component owns a [`Camera2D`], follows either a scene entity (its resolved world position,
//! through [`World::world_position`]) or a position provider, and publishes the active camera as
//! the [`ActiveCamera2D`] scene resource each turn.

use crate::{Camera2D, Camera2DController, Camera2DSnapshot};
use glam::Vec2;
use horizon_core::Rect;
use horizon_core::threading::SnapshotClock;
use horizon_scene::{Component, ComponentId, Context, EntityId, Population, Resources, World};

/// The camera the scene is currently drawn through, published by the active
/// [`Camera2DControllerComponent`] as a world resource.
#[derive(Clone, Copy, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ActiveCamera2D {
    pub camera: Camera2D,
    /// Component that published this camera.
    pub source: ComponentId,
    /// Counts continuity breaks (C# `Camera.Snap()`); changes whenever the camera was snapped.
    pub snaps: u32,
}

/// Remembers which camera and snap count were last captured so continuity breaks reach a [`Camera2DSnapshot`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ActiveCamera2DCursor {
    seen: Option<(ComponentId, u32)>,
}

impl ActiveCamera2D {
    /// Publishes this camera to `snapshot`. Breaks interpolation first when the source changed or the
    /// camera was snapped since the last capture through `cursor`. Returns whether `snapshot` accepted it.
    pub fn capture(
        &self,
        snapshot: &Camera2DSnapshot,
        clock: &SnapshotClock,
        cursor: &mut ActiveCamera2DCursor,
    ) -> bool {
        let now = (self.source, self.snaps);
        if cursor.seen.is_some_and(|seen| seen != now) {
            snapshot.snap();
        }
        cursor.seen = Some(now);
        snapshot.capture(clock, &self.camera)
    }
}

/// Damped follow, deadzone, lookahead, bounds, shake, drag, and zoom for a [`Camera2D`] driven by the scene.
///
/// A position provider, when set, overrides the target entity. A despawned or non-finite target is no
/// target: bounds clamping and shake keep running.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Camera2DControllerComponent {
    pub controller: Camera2DController,
    /// Camera this component drives and publishes. Edit `view_size`, `zoom`, `rotation`, and pixel snap here.
    pub camera: Camera2D,
    /// Entity followed through its resolved world position (parents, `inherit_parent` included).
    pub target: Option<EntityId>,
    /// The name of the entity to follow while [`target`](Self::target) is none that is there. It is looked for again when
    /// entities came or went, and the camera begins at the first one it finds.
    follow: String,
    /// The entities among which it wasn't.
    #[serde(skip)]
    looked_in: Option<Population>,
    /// Only an active component publishes [`ActiveCamera2D`].
    pub active: bool,
    #[serde(skip)]
    provider: Option<Box<dyn FnMut() -> Vec2>>,
    id: Option<ComponentId>,
    published: bool,
    snap_pending: bool,
    snaps: u32,
}

impl Default for Camera2DControllerComponent {
    fn default() -> Self {
        Self::new(Camera2D::default())
    }
}

impl Camera2DControllerComponent {
    pub fn new(camera: Camera2D) -> Self {
        Self {
            controller: Camera2DController::new(),
            camera,
            target: None,
            follow: String::new(),
            looked_in: None,
            active: true,
            provider: None,
            id: None,
            published: false,
            snap_pending: false,
            snaps: 0,
        }
    }

    pub fn following(camera: Camera2D, target: EntityId) -> Self {
        Self {
            target: Some(target),
            ..Self::new(camera)
        }
    }

    /// The name of the entity that it follows, empty for none.
    pub fn follow(&self) -> &str {
        &self.follow
    }

    /// Follows the first entity with this name, or none if it is empty.
    pub fn set_follow(&mut self, name: &str) {
        if self.follow != name {
            // Going over to another one is a way to be seen, and the first one is where it begins.
            let is_first = self.follow.is_empty() && self.target.is_none() && self.id.is_none();
            self.snap_pending |= is_first && !name.is_empty();
            name.clone_into(&mut self.follow);
            (self.target, self.looked_in) = (None, None);
        }
    }

    /// Finds the entity to follow by its name, if it has to be looked for.
    fn look_for_target(world: &mut World, id: ComponentId) {
        let population = world.population();
        let Some(c) = world.component::<Self>(id) else { return };
        if c.follow.is_empty() || c.looked_in == Some(population) || c.target.is_some_and(|target| world.contains(target)) {
            return;
        }
        let target = world.find(&c.follow);
        if let Some(c) = world.component_mut::<Self>(id) {
            (c.target, c.looked_in) = (target, Some(population));
        }
    }

    /// Sets a dynamic position provider that overrides [`Self::target`].
    pub fn set_target_provider(&mut self, provider: impl FnMut() -> Vec2 + 'static) {
        self.provider = Some(Box::new(provider));
    }

    pub fn clear_target_provider(&mut self) {
        self.provider = None;
    }

    pub fn has_target_provider(&self) -> bool {
        self.provider.is_some()
    }

    /// Snaps onto the target at the next turn without damping and breaks render interpolation.
    /// Use [`snap_camera_to_target`] to do it at once.
    pub fn request_snap(&mut self) {
        self.snap_pending = true;
    }

    pub fn trigger_shake(&mut self, intensity: f32, duration: f32) {
        self.controller.trigger_shake(intensity, duration);
    }

    pub fn stop_shake(&mut self) {
        self.controller.stop_shake(&mut self.camera);
    }

    /// Anchored zoom bounded by the controller's `[min_zoom, max_zoom]` and world bounds.
    pub fn zoom_at(&mut self, viewport: Rect, screen: Vec2, zoom: f32) {
        self.controller
            .zoom_at(&mut self.camera, viewport, screen, zoom);
    }

    pub fn begin_drag(&mut self, screen: Vec2) {
        self.controller.begin_drag(screen);
    }

    pub fn drag_to(&mut self, viewport: Rect, screen: Vec2, dt: f32) {
        self.controller
            .drag_to(&mut self.camera, viewport, screen, dt);
    }

    pub fn end_drag(&mut self) {
        self.controller.end_drag();
    }

    /// Writes the current camera to `resources` when active (and retires it when not). Manual edits made
    /// outside a turn (zoom, drag) become visible to drawing through this.
    pub fn publish(&mut self, resources: &mut Resources) {
        let Some(id) = self.id else { return };
        if self.active {
            resources.insert(ActiveCamera2D {
                camera: self.camera,
                source: id,
                snaps: self.snaps,
            });
            self.published = true;
        } else {
            self.retire(resources);
        }
    }

    fn retire(&mut self, resources: &mut Resources) {
        if !std::mem::take(&mut self.published) {
            return;
        }
        if resources
            .get::<ActiveCamera2D>()
            .is_some_and(|a| Some(a.source) == self.id)
        {
            resources.remove::<ActiveCamera2D>();
        }
    }

    fn step(&mut self, target: Option<Vec2>, dt: f32) {
        let target = target.filter(|p| p.is_finite());
        if self.snap_pending
            && let Some(p) = target
        {
            self.snap_pending = false;
            self.controller.snap_to(&mut self.camera, p);
            self.snaps = self.snaps.wrapping_add(1);
            return;
        }
        self.controller.update(&mut self.camera, target, dt);
    }

    /// Resolves the target through the world and runs one step. Runs as a deferred command so the
    /// target's position is read live, after earlier components this turn moved it.
    fn drive(world: &mut World, id: ComponentId, dt: f32) {
        Self::look_for_target(world, id);
        let Some(target) = world.component::<Self>(id).and_then(|c| c.target) else {
            return Self::finish(world, id, None, dt);
        };
        // Missing (despawned) entities resolve to `None`.
        let position = world.world_position(target);
        Self::finish(world, id, position, dt);
    }

    fn finish(world: &mut World, id: ComponentId, position: Option<Vec2>, dt: f32) {
        let Some(c) = world.component_mut::<Self>(id) else {
            return;
        };
        c.step(position, dt);
        Self::finish_publish(world, id);
    }

    /// Writes (or retires) the controller's camera in the world resources.
    fn finish_publish(world: &mut World, id: ComponentId) {
        let Some(c) = world.component_mut::<Self>(id) else {
            return;
        };
        let (camera, snaps, active) = (c.camera, c.snaps, c.active);
        let was_published = std::mem::replace(&mut c.published, active);
        if active {
            world.resources.insert(ActiveCamera2D {
                camera,
                source: id,
                snaps,
            });
        } else if was_published
            && world
                .resources
                .get::<ActiveCamera2D>()
                .is_some_and(|a| a.source == id)
        {
            world.resources.remove::<ActiveCamera2D>();
        }
    }
}

impl Component for Camera2DControllerComponent {
    fn active_changed(&mut self, _owner: EntityId, resources: &mut Resources, active: bool) {
        if active {
            self.publish(resources)
        } else {
            self.retire(resources)
        }
    }
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.id = Some(ctx.component);
        self.publish(ctx.resources);
    }

    fn update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let Some(id) = self.id else { return };
        if let Some(provider) = self.provider.as_mut() {
            let position = provider();
            self.step(Some(position), dt);
            self.publish(ctx.resources);
        } else {
            ctx.commands.defer(move |world| Self::drive(world, id, dt));
        }
    }

    fn removed(&mut self, _owner: EntityId, resources: &mut Resources) {
        self.retire(resources);
    }
}

/// Snaps the controller `id` onto its target at once (C# `SnapToTarget`): no damping, lookahead and shake
/// reset, render interpolation broken through [`ActiveCamera2D::snaps`]. Returns `false` when the component
/// or its target is gone, or the target position is not finite.
pub fn snap_camera_to_target(world: &mut World, id: ComponentId) -> bool {
    let Some(c) = world.component_mut::<Camera2DControllerComponent>(id) else {
        return false;
    };
    let provided = c.provider.as_mut().map(|p| p());
    let target = c.target;
    let position = provided
        .or_else(|| target.and_then(|t| world.world_position(t)))
        .filter(|p| p.is_finite());
    let Some(position) = position else {
        return false;
    };
    let Some(c) = world.component_mut::<Camera2DControllerComponent>(id) else {
        return false;
    };
    c.snap_pending = true;
    c.step(Some(position), 0.0);
    Camera2DControllerComponent::finish_publish(world, id);
    true
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    #[test]
    fn it_follows_whoever_has_the_name() {
        let mut world = World::new();
        let mut camera = Camera2DControllerComponent::new(Camera2D::new(Vec2::new(320.0, 180.0)));
        camera.set_follow("Hero");
        camera.controller.damping = 8.0;
        let rig = world.spawn("Camera");
        world.add(rig, camera).unwrap();
        world.initialize_all();
        let place = |world: &World| world.get::<Camera2DControllerComponent>(rig).unwrap().camera.position;
        world.update(0.1);
        assert_eq!(place(&world), Vec2::ZERO, "there is nobody yet");
        let hero = world.spawn("Hero");
        world.set_world_position(hero, Vec2::new(100.0, 0.0));
        world.update(0.1);
        assert_eq!(place(&world), Vec2::new(100.0, 0.0), "it begins there");
        world.set_world_position(hero, Vec2::new(200.0, 0.0));
        world.update(0.1);
        let on_the_way = place(&world);
        assert!(on_the_way.x > 100.0 && on_the_way.x < 200.0, "{on_the_way}");
        world.destroy(hero);
        for _ in 0..3 {
            world.update(0.1);
        }
        assert_eq!(place(&world), on_the_way, "it stays when its hero is gone");
        let next = world.spawn("Hero");
        world.set_world_position(next, Vec2::new(-50.0, 0.0));
        for _ in 0..200 {
            world.update(0.1);
        }
        assert!(place(&world).abs_diff_eq(Vec2::new(-50.0, 0.0), 0.5), "{}", place(&world));
    }

    #[test]
    fn removing_an_older_controller_preserves_its_sibling_view() {
        let mut world = World::new();
        let rig = world.spawn("rig");
        let first = world
            .add(rig, Camera2DControllerComponent::default())
            .unwrap();
        let second = world
            .add(rig, Camera2DControllerComponent::default())
            .unwrap();
        world.initialize_all();
        world.remove(first);
        assert_eq!(
            world.resources.get::<ActiveCamera2D>().unwrap().source,
            second
        );
        world.remove(second);
        assert!(!world.resources.contains::<ActiveCamera2D>());
    }
}


/// Registers the active camera resource and the complete deterministic controller state.
pub fn register_snapshot_codecs(
    codecs: &mut horizon_scene::SnapshotCodecs,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    codecs.resource("horizon.active-camera-2d/1", encode_snapshot_state::<ActiveCamera2D>,
        decode_snapshot_state::<ActiveCamera2D>)?;
    codecs.component("horizon.camera-2d/1", |value: &Camera2DControllerComponent| {
        if value.has_target_provider() {
            return Err("camera has an external target provider".into());
        }
        encode_snapshot_state(value)
    }, decode_snapshot_state::<Camera2DControllerComponent>)?;
    Ok(())
}

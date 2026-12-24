use glam::Vec2;
use horizon_core::Rect;
use horizon_scene::{Component, ComponentId, Context, EntityId, Transform2D, World};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HitShape2D {
    #[default]
    Aabb,
    Circle,
}

/// Local shape and collision filtering shared by hitboxes and hurtboxes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CombatShape2D {
    pub shape: HitShape2D,
    /// Additional center offset in entity-local units.
    pub offset: Vec2,
    /// Full width and height. Circles use the smaller extent as their diameter.
    pub size: Vec2,
    pub layer: u32,
    pub mask: u32,
    pub active: bool,
}

impl Default for CombatShape2D {
    fn default() -> Self {
        Self {
            shape: HitShape2D::Aabb,
            offset: Vec2::ZERO,
            size: Vec2::ONE,
            layer: 1,
            mask: u32::MAX,
            active: true,
        }
    }
}

impl CombatShape2D {
    pub fn rect(self) -> Rect {
        Rect::from_center_size(self.offset, self.size)
    }

    pub fn set_rect(&mut self, rect: Rect) {
        self.offset = rect.center();
        self.size = rect.size();
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hitbox2D {
    pub bounds: CombatShape2D,
    pub damage: i32,
    pub knockback: Vec2,
    /// Disarm after the first matching hurtbox receives a hit.
    pub one_shot: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hurtbox2D {
    pub bounds: CombatShape2D,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit2DEvent {
    pub source: EntityId,
    pub target: EntityId,
    pub hitbox: ComponentId,
    pub hurtbox: ComponentId,
    pub damage: i32,
    pub knockback: Vec2,
}

impl Component for Hitbox2D {
    fn fixed_update(&mut self, context: &mut Context<'_>, _dt: f32) {
        if self.bounds.active {
            context.commands.observe_fixed::<Self>(resolve_hits);
        }
    }
}

impl Component for Hurtbox2D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanvasLayer {
    pub layout_path: String,
    pub order: i32,
    pub visible: bool,
    /// Whether it has the arrows, Enter, Space and the gamepad while it is visible, and the game doesn't.
    pub menu: bool,
}

impl Default for CanvasLayer {
    fn default() -> Self {
        Self {
            layout_path: String::new(),
            order: 0,
            visible: true,
            menu: false,
        }
    }
}

impl Component for CanvasLayer {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy)]
enum Bounds {
    Aabb(Rect),
    Circle { center: Vec2, radius: f32 },
}

impl Bounds {
    fn new(shape: CombatShape2D, pose: Transform2D) -> Option<Self> {
        let half = shape.size * pose.scale.abs() * 0.5;
        let center = pose.transform_point(shape.offset);
        if !center.is_finite() || !half.is_finite() || half.min_element() <= 0.0 {
            return None;
        }
        Some(match shape.shape {
            HitShape2D::Circle => Self::Circle {
                center,
                radius: half.min_element(),
            },
            HitShape2D::Aabb => {
                let (sin, cos) = pose.rotation.to_radians().sin_cos();
                let half = Vec2::new(
                    cos.abs() * half.x + sin.abs() * half.y,
                    sin.abs() * half.x + cos.abs() * half.y,
                );
                Self::Aabb(Rect::from_center_size(center, half * 2.0))
            }
        })
    }

    fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::Aabb(a), Self::Aabb(b)) => a.intersects(b),
            (
                Self::Circle {
                    center: a,
                    radius: ra,
                },
                Self::Circle {
                    center: b,
                    radius: rb,
                },
            ) => a.distance_squared(b) < (ra + rb).powi(2),
            (Self::Aabb(rect), Self::Circle { center, radius })
            | (Self::Circle { center, radius }, Self::Aabb(rect)) => {
                center.distance_squared(center.clamp(rect.min(), rect.max())) < radius * radius
            }
        }
    }
}

fn slots<T: Component + Copy>(
    world: &World,
    shape: impl Fn(T) -> CombatShape2D,
) -> Vec<(ComponentId, T, CombatShape2D, Bounds)> {
    let mut result = Vec::new();
    for (id, entity) in world.iter() {
        if entity.get::<T>().is_none() || !world.hierarchy_enabled(id) {
            continue;
        }
        let Some(pose) = world.transform(id) else {
            continue;
        };
        for info in entity.component_infos().filter(|info| info.enabled) {
            let Some(&component) = world.component::<T>(info.id) else {
                continue;
            };
            let shape = shape(component);
            if shape.active
                && let Some(bounds) = Bounds::new(shape, pose)
            {
                result.push((info.id, component, shape, bounds));
            }
        }
    }
    result
}

fn resolve_hits(world: &mut World) {
    let hits = slots(world, |hit: Hitbox2D| hit.bounds);
    let hurts = slots(world, |hurt: Hurtbox2D| hurt.bounds);
    for (hitbox, hit, shape, bounds) in hits {
        for &(hurtbox, _, other, hurt_bounds) in &hurts {
            if hitbox.owner == hurtbox.owner
                || shape.mask & other.layer == 0
                || other.mask & shape.layer == 0
                || !bounds.overlaps(hurt_bounds)
            {
                continue;
            }
            if !world
                .component::<Hitbox2D>(hitbox)
                .is_some_and(|hit| hit.bounds.active)
            {
                break;
            }
            if !world
                .component::<Hurtbox2D>(hurtbox)
                .is_some_and(|hurt| hurt.bounds.active)
                || !world.contains(hurtbox.owner)
            {
                continue;
            }
            if hit.one_shot
                && let Some(hit) = world.component_mut::<Hitbox2D>(hitbox)
            {
                hit.bounds.active = false;
            }
            world.send(
                hurtbox.owner,
                &Hit2DEvent {
                    source: hitbox.owner,
                    target: hurtbox.owner,
                    hitbox,
                    hurtbox,
                    damage: hit.damage,
                    knockback: hit.knockback,
                },
            );
            if hit.one_shot {
                break;
            }
        }
    }
}

#[cfg(feature = "effects")]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneLight2D(pub horizon_lighting::Light2D);

#[cfg(feature = "effects")]
impl Component for SceneLight2D {
    fn stays_as_it_is(&self) -> bool {
        true
    }
}

#[cfg(feature = "gameplay")]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Collider2D {
    pub shape: HitShape2D,
    pub offset: Vec2,
    pub size: Vec2,
    pub sensor: bool,
    pub one_way: bool,
    pub tag: String,
    binding: Option<ColliderBinding>,
}

#[cfg(feature = "gameplay")]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ColliderGeometry {
    shape: HitShape2D,
    offset: Vec2,
    size: Vec2,
    sensor: bool,
    one_way: bool,
    tag: String,
}

#[cfg(feature = "gameplay")]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct ColliderBinding {
    body: horizon_physics2d::BodyHandle,
    fixture: horizon_physics2d::ColliderHandle,
    standalone: bool,
    geometry: ColliderGeometry,
}

#[cfg(feature = "gameplay")]
impl Default for Collider2D {
    fn default() -> Self {
        Self {
            shape: HitShape2D::Aabb,
            offset: Vec2::ZERO,
            size: Vec2::ONE,
            sensor: false,
            one_way: false,
            tag: String::new(),
            binding: None,
        }
    }
}

#[cfg(feature = "gameplay")]
impl Collider2D {
    fn release(&mut self, physics: &mut horizon_physics2d::PhysicsWorld2D) {
        if let Some(binding) = self.binding.take() {
            if binding.standalone {
                physics.unlink_body(binding.body);
                physics.world.remove_body(binding.body);
            } else {
                physics.world.remove_collider(binding.fixture);
            }
        }
    }

    fn sync(&mut self, ctx: &mut Context<'_>) {
        use horizon_physics2d::{
            BodyKind, CharacterControllerComponent2D, ColliderRole, ColliderShape, PhysicsWorld2D,
            RigidBody2D,
        };
        let existing = if let Some(body) = ctx.get::<RigidBody2D>() {
            let Some(handle) = body.body else { return };
            Some(handle)
        } else if let Some(body) = ctx.get::<CharacterControllerComponent2D>() {
            let Some(controller) = body.controller() else {
                return;
            };
            Some(controller.body)
        } else {
            None
        };
        let transform = ctx.world_transform();
        // One that nobody gave a size is as big as its entity.
        let own = if self.size == Vec2::ONE && transform.size.min_element() > 0.0 { transform.size } else { self.size };
        let size = (own * transform.scale).abs();
        let offset = self.offset * transform.scale;
        if size.min_element() <= 0.0 || !size.is_finite() || !offset.is_finite() {
            if let Some(physics) = ctx.resources.get_mut::<PhysicsWorld2D>() {
                self.release(physics);
            }
            return;
        }
        let physics = ctx.resources.get_or_default::<PhysicsWorld2D>();
        let geometry = ColliderGeometry {
            shape: self.shape,
            offset,
            size,
            sensor: self.sensor,
            one_way: self.one_way,
            tag: self.tag.clone(),
        };
        if let Some(binding) = &self.binding
            && binding.geometry == geometry
            && (existing == Some(binding.body) || (existing.is_none() && binding.standalone))
            && physics.world.collider(binding.fixture).is_some()
        {
            if binding.standalone
                && physics
                    .world
                    .body(binding.body)
                    .is_some_and(|body| body.position() != transform.position)
                && let Some(body) = physics.world.body_mut(binding.body)
            {
                body.set_position(transform.position);
            }
            return;
        }
        self.release(physics);
        let body = existing.unwrap_or_else(|| {
            let body = physics
                .world
                .create_body(BodyKind::Static, transform.position);
            physics.link_body_with_sync(body, ctx.entity, Vec2::ZERO, false);
            body
        });
        let shape = match geometry.shape {
            HitShape2D::Aabb => ColliderShape::rectangle(offset - size * 0.5, size),
            HitShape2D::Circle => ColliderShape::circle(offset, size.min_element() * 0.5),
        };
        let role = if geometry.sensor {
            ColliderRole::Sensor
        } else {
            ColliderRole::Solid
        };
        if let Some(fixture) =
            physics
                .world
                .add_collider(body, shape, role, &geometry.tag, geometry.one_way)
        {
            self.binding = Some(ColliderBinding {
                body,
                fixture,
                standalone: existing.is_none(),
                geometry,
            });
        }
    }
}

#[cfg(feature = "gameplay")]
impl Component for Collider2D {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.sync(ctx);
    }

    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        self.sync(ctx);
    }

    fn active_changed(
        &mut self,
        _owner: EntityId,
        resources: &mut horizon_scene::Resources,
        active: bool,
    ) {
        if !active && let Some(physics) = resources.get_mut() {
            self.release(physics);
        }
    }

    fn removed(&mut self, owner: EntityId, resources: &mut horizon_scene::Resources) {
        self.active_changed(owner, resources, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Hits(Vec<Hit2DEvent>);

    impl Component for Hits {
        fn message(&mut self, _: &mut Context<'_>, message: &dyn std::any::Any) {
            if let Some(hit) = message.downcast_ref::<Hit2DEvent>() {
                self.0.push(*hit);
            }
        }
    }

    #[test]
    fn hitboxes_observe_fixed_poses_and_disarm_after_the_first_hit() {
        struct MoveTo(Vec2);
        impl Component for MoveTo {
            fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
                let id = ctx.entity;
                let position = self.0;
                ctx.commands.after_fixed::<Self>(false, move |world| {
                    world.set_world_position(id, position);
                });
            }
        }

        let mut world = World::new();
        let attack = world.spawn("attack");
        let first = world.spawn("first");
        let second = world.spawn("second");
        let position = Vec2::new(12.0, 16.0);
        world.set_world_position(first, position);
        world.set_world_position(second, position);
        world.add(
            attack,
            Hitbox2D {
                bounds: CombatShape2D {
                    shape: HitShape2D::Circle,
                    ..Default::default()
                },
                damage: 12,
                knockback: Vec2::new(3.0, 4.0),
                one_shot: true,
            },
        );
        world.add(attack, MoveTo(position));
        for target in [first, second] {
            world.add(target, Hurtbox2D::default());
            world.add(target, Hits::default());
        }
        world.fixed_update(1.0 / 60.0);
        world.fixed_update(1.0 / 60.0);
        let hits = &world.get::<Hits>(first).unwrap().0;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].damage, 12);
        assert_eq!(hits[0].target, first);
        assert!(world.get::<Hits>(second).unwrap().0.is_empty());
        assert!(!world.get::<Hitbox2D>(attack).unwrap().bounds.active);
    }
}

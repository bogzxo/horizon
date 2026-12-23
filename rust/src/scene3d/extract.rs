//! One walk over the world a frame: the pose, mesh and materials of everything that is drawn, each in the
//! instance slot it keeps while it lives.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bytemuck::Zeroable;
use glam::{Affine3, Vec3};

use crate::assets3d::{AssetPath, Keep};
use crate::blockout3d::csg::BlockTree;
use crate::components3d::{
    AudioListener3D, AudioSource3D, Camera3D, DirectionalLight3D, Exposure3D, Grass3D, GrassField3D, LightProbeVolume3D, Material3D, NaniteMesh3D, OmniLight3D, ProbeRefresh3D, PrototypeBlock3D, Quality3D,
    ReflectionProbe3D, Sky3D, SpotLight3D, ToneMap3D, WorldEnvironment3D, behind_the_pivot, block_tree,
};
use crate::core::Color;
use crate::render3d::debug::MARKED;
use crate::render3d::nanite::gpu::*;
use crate::render3d::wind::{Wind, phase};
use crate::render3d::{
    Camera, DebugView, GiMode, GpuLayer, LightProbeVolume, LightStore, MeshHandle, Pick3D, PickAnswer, PickTicket,
    Projection3D, ReflectionProbe, Settings3D, Stats3D, View3D,
};
use crate::scene::{Component, ComponentId, Entity, EntityId, World};

use super::cuts::{Role, is_as_it_was, role};
use super::link::{Link, WorldFrame3D};
use super::materials::{MaterialTable, RunId, block_material, imported, textured};
use super::meshes::{MeshTable, Meshes3D};
use super::ring::Ring;
use super::textures::{TextureTable, Used};

mod plants;

/// More ranges than this are joined, because every range is an upload of its own.
const MOST_RANGES: usize = 256;

/// A cut block that has stood still for so many frames is no longer being dragged, and its mesh is worth keeping.
const CALM: u32 = 30;

/// Metres by which a volume of light probes is larger than its box at least. Lying exactly at its edge, walls would be half
/// inside and half outside.
const REACH: f32 = 0.05;

/// How fine meshes are drawn, see the fields of [`Settings3D`] with the same names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detail3D {
    pub threshold_px: f32,
    pub triangle_budget: u32,
    pub detail_distance: f32,
}

/// How a view is drawn, and from where.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewRequest3D {
    pub layer: GpuLayer,
    /// Pixels.
    pub extent: [u32; 2],
    /// `None` takes the scene's active [`Camera3D`]. Without one the view is left out.
    pub camera: Option<Camera>,
    /// The scene's own quality goes before it.
    pub settings: Settings3D,
    /// What a script asked for, which goes before the scene's quality. `Auto` leaves it to the scene.
    pub quality: Quality3D,
    /// Goes before all of them, for whoever tries it out in an editor.
    pub detail: Option<Detail3D>,
    pub debug: DebugView,
    pub freeze_culling: bool,
    /// The colour of the line round what is [marked](Extractor3D::mark), in sRGB from 0 to 1.
    pub outline: Option<[f32; 3]>,
}

impl Default for ViewRequest3D {
    fn default() -> Self {
        Self {
            layer: GpuLayer::default(),
            extent: [1280, 720],
            camera: None,
            settings: Settings3D::default(),
            quality: Quality3D::Auto,
            detail: None,
            debug: DebugView::default(),
            freeze_culling: false,
            outline: None,
        }
    }
}

/// What a slot was made from, to see when it changes.
#[derive(Clone, PartialEq)]
enum Shape {
    Mesh(NaniteMesh3D),
    Block(PrototypeBlock3D),
    Cut(Box<Cut>),
}

/// A block with everything that acts on it.
#[derive(Clone, PartialEq)]
struct Cut {
    tree: BlockTree,
    /// Frames until the mesh of its last change goes into the cache, 0 if it is there.
    calm: u32,
}

/// Belongs to one component. Its place is the instance's.
struct Slot {
    component: ComponentId,
    /// The next slot of the same entity.
    next: u32,
    /// The walk that last came by.
    seen: u32,
    shape: Shape,
    mesh: Option<MeshHandle>,
    /// Of the mesh the materials were chosen for.
    version: u32,
    /// Of a block, from its canonical mesh.
    scale: Vec3,
    overrides: Vec<Material3D>,
    materials: Option<RunId>,
    /// What the materials took from the texture table, and its version then.
    textures: Vec<Used>,
    texture_version: u32,
    /// Of [`MaterialTable::raster_flags`].
    raster: u32,
    /// Its mesh has weights for the wind.
    sways: bool,
    /// `INSTANCE_GLASS` for one with glass.
    glass: bool,
    /// From the shape: `GpuInstance::tint`, what its size is multiplied by to get `max_scale`, and how much coarser it
    /// may be, as flags.
    look: (u32, f32, u32),
    /// The pose the instance was last made for and whether it was shown. `None` when something else about it
    /// has changed since.
    made_for: Option<(Affine3, bool)>,
    /// Its shared parts. Never there unless [`Extractor3D::share_parts`] is on.
    plant: Option<Box<plants::Plant>>,
}

#[derive(Clone, Copy)]
struct LastView {
    /// The entity it looked from, `None` for a camera of the caller's.
    from: Option<EntityId>,
    camera: Camera,
    /// Of the frame that was drawn before that one.
    previous: Camera,
}

/// Belongs to the simulation, one for each [`World`] that is drawn in 3D.
///
/// Everything about the renderer that could go wrong is taken care of here and in
/// [`SceneRenderer3D`](super::SceneRenderer3D): a dropped frame, a lost device or another scene in between
/// need no call.
#[derive(Default)]
pub struct Extractor3D {
    ring: Ring,
    link: Arc<Link>,
    meshes: MeshTable,
    materials: MaterialTable,
    textures: TextureTable,
    /// As the last extracted frame has them. A place is stable while its component lives.
    instances: Vec<GpuInstance>,
    slots: Vec<Option<Slot>>,
    free: Vec<u32>,
    /// The first slot of each entity, by its index.
    heads: Vec<u32>,
    /// One bit an instance that differs from the last frame's.
    dirty: Vec<u64>,
    lights: Vec<GpuLight>,
    probes: Vec<ReflectionProbe>,
    light_probes: Vec<LightProbeVolume>,
    /// The fields of grass that are switched on, and where they are.
    grass: Vec<(ComponentId, Vec3)>,
    /// The sources of sound that are switched on, and where they are. The first entity that listens, too.
    sounds: Vec<(ComponentId, Affine3)>,
    listener: Option<EntityId>,
    light: Option<Arc<dyn LightStore>>,
    views: Vec<LastView>,
    camera: Option<EntityId>,
    walks: u32,
    cut: bool,
    marked: HashSet<EntityId>,
    /// Whether an instance of this frame has more that is new than its mark.
    differs: bool,
    /// See [`share_parts`](Self::share_parts).
    shares: bool,
    /// By model, with the version of the mesh it belongs to.
    outlines: HashMap<AssetPath, (u32, Arc<plants::Outline>)>,
    made_parts: Vec<GpuInstance>,
    /// See [`set_time`](Self::set_time).
    time: f64,
}

impl Extractor3D {
    /// Where meshes come from. Without a library nothing but the sky is drawn.
    pub fn set_library(&mut self, library: Option<&Meshes3D>) {
        if self.meshes.set_library(library) {
            self.textures.set_library(library);
            self.light = library.and_then(Meshes3D::light);
            for slot in self.slots.iter_mut().flatten() {
                slot.textures.clear();
                slot.version = 0;
            }
        }
    }

    /// The seconds the world of the next frame has run. The wind goes by them, so it stops in a pause and any moment can be
    /// drawn again.
    pub fn set_time(&mut self, seconds: f64) {
        self.time = seconds;
    }

    /// Whether something isn't drawn yet as it should be, because a mesh or texture isn't ready.
    pub fn is_loading(&self) -> bool {
        self.meshes.is_loading() || self.textures.is_loading()
    }

    /// Whether a texture is still on its way, also one that only gets the size it is seen with. A picture that is
    /// compared with others waits for this and for [`is_loading`](Self::is_loading).
    pub fn is_sharpening(&self) -> bool {
        self.textures.is_busy()
    }

    /// The next frame has nothing to do with the last one: a snapshot was restored, the time jumped, or the
    /// camera was moved to another place. New scenes, new cameras and cameras of other entities cut by
    /// themselves.
    pub fn cut(&mut self) {
        self.cut = true;
    }

    /// With `true`, a frame that would look like the last one is not drawn again, and the layers keep their
    /// picture. For a view inside a window that is redrawn for other reasons, such as an editor's.
    pub fn rest_when_still(&self, on: bool) {
        self.link.rest_when_still(on);
    }

    /// Whether the program goes on without a picture of this scene while the renderer is made, which can take
    /// seconds. Otherwise the first frame waits for it.
    pub fn wait_for_renderer(&self, on: bool) {
        self.link.wait_for_renderer(on);
    }

    /// Whether the renderer has drawn this scene.
    pub fn was_drawn(&self) -> bool {
        self.link.drawn() > 0
    }

    /// Asks what is under a pixel of a view, counted in [`ViewRequest3D::extent`], for a caller who has no hold of
    /// the renderer. It is drawn with the next frame and answered a few frames later, see [`picked`](Self::picked).
    pub fn pick(&self, view: usize, pixel: [u32; 2]) -> PickTicket {
        self.link.ask(view, pixel)
    }

    /// The answer to a [`pick`](Self::pick). Once it is not `Pending` the ticket is used up.
    /// [`entity_at`](Self::entity_at) says which entity it is.
    pub fn picked(&self, ticket: PickTicket) -> PickAnswer {
        self.link.answer(ticket)
    }

    /// Chooses what [`ViewRequest3D::outline`] draws its line round, in place of what was chosen before. The children
    /// of an entity are not part of it.
    pub fn mark(&mut self, entities: impl IntoIterator<Item = EntityId>) {
        let entities: HashSet<_> = entities.into_iter().collect();
        for slot in self.slots.iter_mut().flatten() {
            let owner = &slot.component.owner;
            if entities.contains(owner) != self.marked.contains(owner) {
                slot.made_for = None;
            }
        }
        self.marked = entities;
    }

    /// What the renderer did for this world a few frames ago. It is kept from the first time
    /// somebody asks, so that answer is empty.
    pub fn read_stats(&self, into: &mut Stats3D) {
        self.link.read_stats(into);
    }

    /// The entity whose [`Camera3D`] the world is seen from: the first one that is active, on an entity that
    /// is enabled.
    pub fn active_camera(&mut self, world: &World) -> Option<EntityId> {
        let active = |id: EntityId, entity: &Entity| {
            component::<Camera3D>(world, entity).is_some_and(|(_, camera)| camera.active)
                && world.hierarchy_enabled(id)
        };
        // Most of the time nothing changed. Another camera only counts when it comes first, and a world
        // where two are active for long is a mistake anyway.
        if let Some(id) = self.camera
            && world.entity(id).is_some_and(|entity| active(id, entity))
        {
            return self.camera;
        }
        self.camera = world.iter().find(|(id, entity)| active(*id, entity)).map(|(id, _)| id);
        self.camera
    }

    /// The fields of grass that the last frame found, for [`Grass3D::grow`].
    pub fn grass(&self) -> &[(ComponentId, Vec3)] {
        &self.grass
    }

    /// The camera that a [`ViewRequest3D`] without one of its own takes, where it really stands: at the end of its
    /// [`SpringArm3D`] if it has one. An editor starts here to show a scene as the game does.
    pub fn own_camera(&mut self, world: &World, interpolation: f32) -> Option<(EntityId, Camera)> {
        let id = self.active_camera(world)?;
        let (_, camera) = component::<Camera3D>(world, world.entity(id)?)?;
        let (_, rotation, position) = world.interpolated_matrix(id, interpolation)?.to_scale_rotation_translation();
        let position = position + behind_the_pivot(world, id, interpolation);
        let projection = camera.projection();
        Some((id, Camera { position, rotation: rotation.normalize(), projection, near: camera.near }))
    }

    /// Every [`AudioSource3D`] that is switched on, where the last frame had it.
    #[cfg(feature = "audio")]
    pub(crate) fn sounds(&self) -> &[(ComponentId, Affine3)] {
        &self.sounds
    }

    /// Where the last frame is heard from: the first active [`AudioListener3D`], or else the camera. One below a
    /// [`SpringArm3D`] is at its end, as the camera is.
    #[cfg(feature = "audio")]
    pub(crate) fn ears(&mut self, world: &World, interpolation: f32) -> Option<Affine3> {
        let id = self.listener.or_else(|| self.active_camera(world))?;
        let mut place = world.interpolated_matrix(id, interpolation)?;
        place.translation += behind_the_pivot(world, id, interpolation);
        Some(place)
    }

    /// `interpolation` is `Frame::interpolation`: how far the frame is from the last tick to the next.
    pub fn extract(&mut self, world: &World, interpolation: f32, views: &[ViewRequest3D]) -> WorldFrame3D {
        // A frame that was made but never drawn leaves the poses of the one before it on the screen. One that
        // is still on its way will be drawn.
        let drawn = self.ring.is_held() || self.link.drawn() >= self.ring.epoch();
        let cut = std::mem::take(&mut self.cut) || self.ring.epoch() == 0;
        self.walks = self.walks.wrapping_add(1);
        self.differs = false;
        self.dirty.clear();
        self.dirty.resize(self.instances.len().div_ceil(64), 0);
        self.lights.clear();
        self.probes.clear();
        self.light_probes.clear();
        self.grass.clear();
        self.sounds.clear();
        self.listener = None;
        self.meshes.update(self.ring.epoch() + 1);
        if let Some(budget) = views.iter().map(|view| view.settings.texture_budget_bytes).max() {
            self.textures.set_budget(budget);
        }
        // Read once: what is sent has to fit what the renderer is told the frame needs.
        let taken = self.link.taken();
        self.textures.update(taken, self.ring.epoch() + 1, self.link.bc7());
        let mut environment = GpuEnvironment::default();
        let mut look = None;
        let walk = Walk { world, alpha: interpolation, fresh: cut, drawn };
        for (id, entity) in world.iter() {
            self.entity(&walk, id, entity, &mut environment, &mut look);
        }
        self.remove_the_gone();
        environment.probe_count = self.probes.len() as u32;

        let own = self.own_camera(world, interpolation);

        // The eye sees nothing of it if a texture comes a few frames later, and there are thousands of instances.
        if self.walks.is_multiple_of(4) && !views.is_empty() {
            for request in views {
                if let Some(camera) = request.camera.or(own.map(|(_, camera)| camera)) {
                    self.look_at_textures(&camera, request.extent[1] as f32 * request.settings.render_scale);
                }
            }
            self.textures.settle();
        }

        let moved = self.ring.advance();
        for gap in [0, 8, 64, u32::MAX] {
            ranges(&self.dirty, gap, moved);
            if moved.len() <= MOST_RANGES {
                break;
            }
        }
        let loading = self.is_loading();
        let world = self.ring.fill(&self.instances, &self.materials, |out| {
            out.only_marks = !self.differs;
            out.lights.extend_from_slice(&self.lights);
            out.probes.extend_from_slice(&self.probes);
            out.light_probes.extend_from_slice(&self.light_probes);
            if let Some(grown) = world.resources.get::<Grass3D>() {
                out.grass.extend(self.grass.iter().filter_map(|(field, _)| grown.of(field.owner)).cloned());
            }
            self.meshes.send(taken, &mut out.meshes);
            self.textures.send(&mut out.textures);
            out.texture_layers = self.textures.layers();
            for request in views {
                let (from, camera) = match (request.camera, own) {
                    (Some(camera), _) => (None, camera),
                    (None, Some((id, camera))) => (Some(id), camera),
                    (None, None) => continue,
                };
                let at = out.views.len();
                let last = self.views.get(at).filter(|last| last.from == from && !cut).copied();
                let previous = match last {
                    Some(last) if drawn => last.camera,
                    Some(last) => last.previous,
                    None => camera,
                };
                let now = LastView { from, camera, previous };
                match self.views.get_mut(at) {
                    Some(view) => *view = now,
                    None => self.views.push(now),
                }
                let mut settings = settings_of(request, look);
                if loading {
                    // What a light probe sees now would be wrong as soon as the next wall is there.
                    settings.light_probe_faces = 0;
                }
                out.views.push(View3D {
                    layer: request.layer,
                    extent: request.extent.map(|e| e.max(1)),
                    camera,
                    previous,
                    cut: last.is_none(),
                    seconds: None,
                    settings,
                    debug: request.debug,
                    freeze_culling: request.freeze_culling,
                    outline: request.outline.filter(|_| !self.marked.is_empty()),
                });
            }
            out.environment = environment;
            out.wind = look.map(|look| wind_of(look, self.time)).unwrap_or_default();
        });
        self.views.truncate(world.views.len());
        WorldFrame3D { world, since: taken, link: self.link.clone(), light: self.light.clone() }
    }

    /// The entity a pick hit, unless it is gone.
    pub fn entity_at(&self, pick: &Pick3D) -> Option<EntityId> {
        let owner = self.trunk(pick.instance)?.component.owner;
        (owner.index() as u32 == pick.entity).then_some(owner)
    }

    /// The lowest and highest corner of everything an entity itself shows, in the world, where the last frame had
    /// it. `None` while nothing of it is ready.
    pub fn bounds(&self, id: EntityId) -> Option<(Vec3, Vec3)> {
        let mut at = *self.heads.get(id.index())?;
        let mut sum: Option<(Vec3, Vec3)> = None;
        while let Some(Some(slot)) = self.slots.get(at as usize) {
            if slot.component.owner != id {
                return None;
            }
            at = slot.next;
            let Some((low, high)) = box_of(slot, &self.meshes) else { continue };
            sum = Some(sum.map_or((low, high), |sum| (sum.0.min(low), sum.1.max(high))));
        }
        sum
    }

    /// Tells every texture how many texels it needs for a picture of `height` pixels. What is hidden or behind the
    /// camera counts too, so that nothing has to come when the camera turns.
    fn look_at_textures(&mut self, camera: &Camera, height: f32) {
        for slot in self.slots.iter().flatten().filter(|slot| !slot.textures.is_empty()) {
            let (Some((low, high)), Some((matrix, _))) = (box_of(slot, &self.meshes), slot.made_for) else { continue };
            // Pixels that a metre has at the nearest point of its box.
            let pixels = match camera.projection {
                Projection3D::Perspective { fov } => {
                    let away = camera.position.clamp(low, high).distance(camera.position).max(camera.near);
                    height * 0.5 / ((fov.to_radians() * 0.5).tan() * away)
                }
                Projection3D::Orthographic { height: metres } => height / metres,
            };
            let scale = (matrix.matrix3 * glam::Mat3::from_diagonal(slot.scale)).to_cols_array_2d();
            let scale = scale.map(|axis| Vec3::from(axis).length_squared()).into_iter().fold(0.0, f32::max).sqrt();
            for used in &slot.textures {
                self.textures.see(used.texture, used.metres * scale * pixels);
            }
        }
    }

    fn entity<'w>(
        &mut self,
        walk: &Walk<'w>,
        id: EntityId,
        entity: &'w Entity,
        environment: &mut GpuEnvironment,
        look: &mut Option<&'w WorldEnvironment3D>,
    ) {
        // Found once an entity, and only if it has something to show.
        let mut place = None;
        let mut place = || *place.get_or_insert_with(|| (is_shown(walk.world, id), walk.matrix(id)));
        for info in entity.component_infos() {
            use std::any::TypeId;
            let kind = info.type_id;
            if kind == TypeId::of::<NaniteMesh3D>() {
                let (Some(mesh), (shown, Some(matrix))) = (walk.world.component::<NaniteMesh3D>(info.id), place())
                else {
                    continue;
                };
                let at = self.slot(info.id, |shape| matches!(shape, Shape::Mesh(old) if old == mesh), || {
                    Shape::Mesh(mesh.clone())
                });
                self.instance(walk, entity, at, matrix, shown && info.enabled && mesh.visible);
            } else if kind == TypeId::of::<PrototypeBlock3D>() {
                let (Some(block), (shown, Some(matrix))) = (walk.world.component::<PrototypeBlock3D>(info.id), place())
                else {
                    continue;
                };
                let plain = || Shape::Block(block.clone());
                let at = match role(walk.world, entity, info.id, block) {
                    // What is switched off keeps its mesh.
                    _ if !info.enabled => self.slot(info.id, |_| true, plain),
                    Role::Cut => self.cut_slot(walk.world, id, entity, info.id, block),
                    Role::Whole => {
                        self.slot(info.id, |shape| matches!(shape, Shape::Block(old) if old == block), plain)
                    }
                    Role::Part => continue,
                };
                self.instance(walk, entity, at, matrix, shown && info.enabled);
            } else if !info.enabled {
                continue;
            } else if kind == TypeId::of::<OmniLight3D>() {
                let (Some(light), (true, Some(matrix))) = (walk.world.component::<OmniLight3D>(info.id), place())
                else {
                    continue;
                };
                self.lights.push(GpuLight {
                    position: matrix.translation.into(),
                    range: light.range,
                    color: rgb(light.color, light.intensity),
                    kind: LIGHT_OMNI,
                    direction: Vec3::NEG_Z.into(),
                    cos_outer: -1.0,
                    cos_inner: -1.0,
                    source_radius: light.source_radius,
                    shadow: if light.cast_shadows { LIGHT_CASTS_SHADOWS } else { 0 },
                    flags: 0,
                });
            } else if kind == TypeId::of::<SpotLight3D>() {
                let (Some(light), (true, Some(matrix))) = (walk.world.component::<SpotLight3D>(info.id), place())
                else {
                    continue;
                };
                let outer = light.outer_angle.clamp(0.1, 89.0);
                let inner = light.inner_angle.clamp(0.0, outer);
                self.lights.push(GpuLight {
                    position: matrix.translation.into(),
                    range: light.range,
                    color: rgb(light.color, light.intensity),
                    kind: LIGHT_SPOT,
                    direction: forward(&matrix).into(),
                    cos_outer: outer.to_radians().cos(),
                    cos_inner: inner.to_radians().cos(),
                    source_radius: light.source_radius,
                    shadow: if light.cast_shadows { LIGHT_CASTS_SHADOWS } else { 0 },
                    flags: 0,
                });
            } else if kind == TypeId::of::<DirectionalLight3D>() {
                let (Some(sun), (true, Some(matrix))) = (walk.world.component::<DirectionalLight3D>(info.id), place())
                else {
                    continue;
                };
                // There is one sun, the first.
                if environment.sun_color == [0.0; 3] {
                    environment.sun_direction = forward(&matrix).into();
                    environment.sun_cos_radius = (sun.angular_size * 0.5).to_radians().cos();
                    environment.sun_color = rgb(sun.color, sun.illuminance);
                    environment.flags |= if sun.cast_shadows { SUN_SHADOWS } else { 0 };
                }
            } else if kind == TypeId::of::<ReflectionProbe3D>() {
                let (Some(probe), (true, Some(matrix))) = (walk.world.component::<ReflectionProbe3D>(info.id), place())
                else {
                    continue;
                };
                let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                self.probes.push(ReflectionProbe {
                    entity: id.index() as u32,
                    position,
                    rotation: rotation.normalize(),
                    half_extent: probe.size * scale.abs() * 0.5,
                    blend: probe.blend,
                    priority: probe.priority,
                    always: probe.refresh == ProbeRefresh3D::Always,
                });
            } else if kind == TypeId::of::<LightProbeVolume3D>() {
                let (Some(volume), (true, Some(matrix))) =
                    (walk.world.component::<LightProbeVolume3D>(info.id), place())
                else {
                    continue;
                };
                let (scale, rotation, position) = matrix.to_scale_rotation_translation();
                let blend = volume.blend.max(0.0);
                self.light_probes.push(LightProbeVolume {
                    entity: id.index() as u32,
                    position,
                    rotation: rotation.normalize(),
                    // The renderer fades inside of the box, and a box that ends at the walls has to light them in full.
                    half_extent: (volume.size * scale).abs() * 0.5 + blend.max(REACH),
                    spacing: volume.spacing,
                    blend,
                    priority: volume.priority,
                });
            } else if kind == TypeId::of::<GrassField3D>() && walk.world.hierarchy_enabled(id) {
                // One for each entity, as it is kept by.
                if let Some(matrix) = place().1
                    && self.grass.last().is_none_or(|(last, _)| last.owner != id)
                {
                    self.grass.push((info.id, matrix.translation.into()));
                }
            } else if kind == TypeId::of::<AudioSource3D>() && walk.world.hierarchy_enabled(id) {
                if let Some(matrix) = place().1 {
                    self.sounds.push((info.id, matrix));
                }
            } else if kind == TypeId::of::<AudioListener3D>()
                && self.listener.is_none()
                && walk.world.component::<AudioListener3D>(info.id).is_some_and(|ears| ears.active)
                && walk.world.hierarchy_enabled(id)
            {
                self.listener = Some(id);
            } else if kind == TypeId::of::<WorldEnvironment3D>()
                && look.is_none()
                && walk.world.hierarchy_enabled(id)
                && let Some(from) = walk.world.component::<WorldEnvironment3D>(info.id)
            {
                *look = Some(from);
                *environment = GpuEnvironment {
                    sun_direction: environment.sun_direction,
                    sun_cos_radius: environment.sun_cos_radius,
                    sun_color: environment.sun_color,
                    flags: environment.flags | sky_flags(from),
                    ..environment_of(from)
                };
            }
        }
    }

    /// The slot of a block that others act on. Its mesh follows them one step after the other.
    fn cut_slot(
        &mut self,
        world: &World,
        id: EntityId,
        entity: &Entity,
        component: ComponentId,
        block: &PrototypeBlock3D,
    ) -> usize {
        let tree = || block_tree(world, id).unwrap_or_else(|| BlockTree::new(block.spec(), &block.material));
        let at = self.slot(component, |shape| matches!(shape, Shape::Cut(_)), || {
            Shape::Cut(Box::new(Cut { tree: tree(), calm: 0 }))
        });
        let Some(Slot { shape: Shape::Cut(cut), mesh: Some(mesh), .. }) = &mut self.slots[at] else { return at };
        if !is_as_it_was(world, entity, block, &cut.tree) {
            let tree = tree();
            if self.meshes.recut(*mesh, &tree, Keep::Passing) {
                **cut = Cut { tree, calm: CALM };
            }
        } else if cut.calm > 1 || (cut.calm == 1 && self.meshes.recut(*mesh, &cut.tree, Keep::Final)) {
            cut.calm -= 1;
        }
        at
    }

    /// The slot of a component, made or changed so that it has the shape.
    fn slot(&mut self, id: ComponentId, is: impl Fn(&Shape) -> bool, shape: impl FnOnce() -> Shape) -> usize {
        let index = id.owner.index();
        if self.heads.len() <= index {
            self.heads.resize(index + 1, NONE);
        }
        let mut at = self.heads[index];
        while at != NONE {
            let Some(slot) = &mut self.slots[at as usize] else { break };
            if slot.component == id {
                if !is(&slot.shape) {
                    let shape = shape();
                    // The new mesh first, so that one they share isn't given up in between.
                    let (mesh, scale) = mesh_of(&mut self.meshes, id, &shape);
                    if let Some(old) = std::mem::replace(&mut slot.mesh, mesh) {
                        self.meshes.release(old);
                    }
                    (slot.look, slot.made_for) = (look_of(&shape), None);
                    (slot.shape, slot.scale, slot.version) = (shape, scale, 0);
                    if let Some(plant) = slot.plant.take() {
                        self.uproot(*plant);
                    }
                }
                return at as usize;
            }
            at = slot.next;
        }
        let shape = shape();
        let (mesh, scale) = mesh_of(&mut self.meshes, id, &shape);
        let slot = Slot {
            component: id,
            next: self.heads[index],
            seen: self.walks.wrapping_sub(1),
            look: look_of(&shape),
            made_for: None,
            shape,
            mesh,
            version: 0,
            scale,
            overrides: vec![],
            materials: None,
            textures: vec![],
            texture_version: 0,
            raster: 0,
            sways: false,
            glass: false,
            plant: None,
        };
        let at = self.vacant();
        self.slots[at] = Some(slot);
        self.heads[index] = at as u32;
        at
    }

    /// A place in the list of instances that nobody has.
    fn vacant(&mut self) -> usize {
        let at = self.free.pop().map_or(self.slots.len(), |at| at as usize);
        if at == self.slots.len() {
            self.slots.push(None);
            self.instances.push(GpuInstance::zeroed());
            self.dirty.resize(self.instances.len().div_ceil(64), 0);
        }
        at
    }

    fn instance(&mut self, walk: &Walk, entity: &Entity, at: usize, matrix: Affine3, shown: bool) {
        if self.shares {
            self.grow(at);
        }
        let Some(slot) = &mut self.slots[at] else { return };
        slot.seen = self.walks;
        let (version, ready) = slot.mesh.map_or((NONE, None), |mesh| self.meshes.get(mesh));
        let same = slot.overrides.iter().eq(entity.components::<Material3D>());
        let since = std::mem::replace(&mut slot.texture_version, self.textures.version);
        let retouched = since != self.textures.version
            && slot.textures.iter().any(|used| self.textures.changed_since(used.texture, since));
        if slot.version != version || !same || retouched {
            slot.version = version;
            slot.made_for = None;
            // Given back when the new materials have theirs, so that a texture in both stays where it is.
            let old_textures = std::mem::take(&mut slot.textures);
            if !same {
                slot.overrides.clear();
                slot.overrides.extend(entity.components::<Material3D>().cloned());
                if let Some(plant) = &mut slot.plant {
                    plant.repaint();
                }
            }
            let old = slot.materials.take();
            if let Some(ready) = ready {
                let block = |name: &str| match &slot.shape {
                    Shape::Block(block) => Some(block_material(&block.material)),
                    Shape::Cut(_) => Some(block_material(name)),
                    Shape::Mesh(_) => None,
                };
                let count = (ready.mesh.header().material_slot_count as usize).max(1);
                let run = self.materials.acquire((0..count).map(|i| {
                    let name = ready.slots.get(i).map_or("", String::as_str);
                    let metres = ready.texture_metres.get(i).copied().unwrap_or(f32::INFINITY);
                    let named = |m: &&Material3D| if m.slot.is_empty() { i == 0 } else { m.slot == name };
                    let own = ready.materials.get(i).and_then(Option::as_ref);
                    if let Some(from) = slot.overrides.iter().rfind(named) {
                        textured(from, metres, &mut self.textures, &mut slot.textures)
                    } else if let Some(block) = block(name) {
                        block.into()
                    } else if let Some(from) = own {
                        imported(from, &ready.textures, metres, &mut self.textures, &mut slot.textures)
                    } else {
                        GpuMaterial::default().into()
                    }
                }));
                slot.materials = Some(run);
                let cooked = |slot: usize| {
                    let from = ready.materials.get(slot).and_then(Option::as_ref);
                    from.is_some_and(|m| m.two_sided || m.alpha_cutout > 0.0)
                };
                slot.raster = self.materials.raster_flags(run, cooked);
                slot.glass = self.materials.has_glass(run);
                slot.sways = ready.mesh.header().flags & CLUSTER_SWAYS != 0;
            }
            if let Some(old) = old {
                self.materials.release(old);
            }
            old_textures.into_iter().for_each(|used| self.textures.release(used.texture));
        }

        let old = &self.instances[at];
        // Most things stand still, and what stood still in the last frame too has nothing to upload.
        let settled = old.world == old.prev_world && old.max_scale == old.prev_max_scale;
        if slot.made_for.replace((matrix, shown)) == Some((matrix, shown)) && settled {
            return;
        }
        let mut now = GpuInstance::zeroed();
        if let (Some(mesh), Some(run), true) = (slot.mesh, slot.materials, shown) {
            let cast_shadows = !matches!(&slot.shape, Shape::Mesh(mesh) if !mesh.cast_shadows);
            let (tint, finer, coarser) = slot.look;
            let matrix = Affine3 {
                matrix3: matrix.matrix3 * glam::Mat3::from_diagonal(slot.scale),
                translation: matrix.translation,
            };
            let rows = matrix.matrix3.transpose();
            let t = matrix.translation;
            now.world = [rows.x_axis.extend(t.x), rows.y_axis.extend(t.y), rows.z_axis.extend(t.z)].map(Into::into);
            now.max_scale = largest_scale(&matrix) * finer;
            now.mesh = mesh.0;
            now.material_base = self.materials.base(run);
            now.entity = slot.component.owner.index() as u32;
            now.tint = tint;
            now.flags = INSTANCE_VISIBLE | coarser | slot.raster;
            now.user = if self.marked.contains(&slot.component.owner) { MARKED } else { 0 };
            if matrix.matrix3.determinant() < 0.0 {
                now.flags |= INSTANCE_MIRRORED;
            }
            if slot.glass {
                // Glass goes the masked way, which the compute rasteriser doesn't have.
                now.flags &= !INSTANCE_NO_HOLES;
                now.flags |= INSTANCE_GLASS | INSTANCE_FORCE_MASKED;
            }
            if !cast_shadows {
                now.flags |= INSTANCE_NO_SHADOW;
            }
            // What was on the screen last, not where the last tick had it. An instance that wasn't on it, or
            // that had another mesh, has not moved.
            let was = old.flags & INSTANCE_VISIBLE != 0 && old.mesh == now.mesh && !walk.fresh;
            if slot.sways && !slot.glass {
                // It keeps its phase when it moves, or it would jump to another moment of its swaying.
                let phase = if was { old.flags >> INSTANCE_PHASE_SHIFT & 63 } else { phase(t.into()) };
                now.flags |= INSTANCE_SWAYS | phase << INSTANCE_PHASE_SHIFT | turn(&matrix) << INSTANCE_TURN_SHIFT;
            }
            (now.prev_world, now.prev_max_scale) = match (was, walk.drawn) {
                (false, _) => (now.world, now.max_scale),
                (true, true) => (old.world, old.max_scale),
                (true, false) => (old.prev_world, old.prev_max_scale),
            };
        }
        self.place_parts(at, &mut now);
        self.write(at, now);
    }

    fn write(&mut self, at: usize, now: GpuInstance) {
        let old = &mut self.instances[at];
        if bytemuck::bytes_of(old) != bytemuck::bytes_of(&now) {
            self.differs |= GpuInstance { user: now.user, ..*old } != now;
            *old = now;
            self.dirty[at / 64] |= 1 << (at % 64);
        }
    }

    /// Slots the walk didn't come by belong to components that are gone. Others get them from the next
    /// frame on, so that nobody inherits a pose.
    fn remove_the_gone(&mut self) {
        for at in 0..self.slots.len() {
            let Some(slot) = self.slots[at].take_if(|slot| slot.seen != self.walks) else { continue };
            let index = slot.component.owner.index();
            if self.heads[index] == at as u32 {
                self.heads[index] = slot.next;
            } else {
                let mut before = self.heads[index];
                while let Some(Some(other)) = self.slots.get_mut(before as usize) {
                    if other.next == at as u32 {
                        other.next = slot.next;
                        break;
                    }
                    before = other.next;
                }
            }
            if let Some(mesh) = slot.mesh {
                self.meshes.release(mesh);
            }
            if let Some(run) = slot.materials {
                self.materials.release(run);
            }
            slot.textures.into_iter().for_each(|used| self.textures.release(used.texture));
            if let Some(plant) = slot.plant {
                self.uproot(*plant);
            }
            self.write(at, GpuInstance::zeroed());
            self.free.push(at as u32);
        }
    }
}

/// The lowest and highest corner of what a slot shows, in the world. `None` while it shows nothing.
fn box_of(slot: &Slot, meshes: &MeshTable) -> Option<(Vec3, Vec3)> {
    let (matrix, true) = slot.made_for? else { return None };
    let header = meshes.get(slot.mesh?).1?.mesh.header();
    let (low, high) = (Vec3::from(header.bounds_min) * slot.scale, Vec3::from(header.bounds_max) * slot.scale);
    let centre = matrix.transform_point3((low + high) * 0.5);
    let half = (high - low).abs() * 0.5;
    let half = matrix.matrix3.x_axis.abs() * half.x
        + matrix.matrix3.y_axis.abs() * half.y
        + matrix.matrix3.z_axis.abs() * half.z;
    Some((centre - half, centre + half))
}

struct Walk<'w> {
    world: &'w World,
    alpha: f32,
    /// Nothing has a last pose.
    fresh: bool,
    /// The last extracted frame is, or will be, on the screen.
    drawn: bool,
}

impl Walk<'_> {
    fn matrix(&self, id: EntityId) -> Option<Affine3> {
        self.world.interpolated_matrix(id, self.alpha)
    }
}

/// The first enabled component of a type.
pub(super) fn component<'w, T: Component>(world: &'w World, entity: &Entity) -> Option<(ComponentId, &'w T)> {
    let kind = std::any::TypeId::of::<T>();
    let info = entity.component_infos().find(|info| info.enabled && info.type_id == kind)?;
    Some((info.id, world.component::<T>(info.id)?))
}

fn is_shown(world: &World, id: EntityId) -> bool {
    let mut next = Some(id);
    while let Some(entity) = next.and_then(|id| world.entity(id)) {
        if !entity.enabled || !entity.visible {
            return false;
        }
        next = entity.parent();
    }
    true
}

fn mesh_of(meshes: &mut MeshTable, id: ComponentId, shape: &Shape) -> (Option<MeshHandle>, Vec3) {
    match shape {
        Shape::Mesh(mesh) => (meshes.file(&mesh.asset), Vec3::ONE),
        Shape::Block(block) => meshes.block(&block.spec()).map_or((None, Vec3::ONE), |(mesh, scale)| (Some(mesh), scale)),
        Shape::Cut(cut) => (meshes.cut(id, &cut.tree), Vec3::ONE),
    }
}

/// See `Slot::look`.
fn look_of(shape: &Shape) -> (u32, f32, u32) {
    match shape {
        // A larger scale asks for finer levels. A smaller one than the real one would also shrink the spheres
        // of the LOD test, and then a cut could have holes, so a coarser mesh says so in its flags.
        Shape::Mesh(mesh) => {
            let finer = (-mesh.lod_bias.clamp(-8.0, 0.0)).exp2();
            (tint_of(mesh.tint), finer, coarser_flags(mesh.lod_bias.clamp(0.0, 8.0).exp2()))
        }
        Shape::Block(_) | Shape::Cut(_) => (0, 1.0, 0),
    }
}

/// Merges the set bits into ranges, over holes of up to `gap` instances.
fn ranges(dirty: &[u64], gap: u32, into: &mut Vec<std::ops::Range<u32>>) {
    into.clear();
    for (word, bits) in dirty.iter().enumerate() {
        let mut bits = *bits;
        while bits != 0 {
            let first = bits.trailing_zeros();
            let length = (bits >> first).trailing_ones();
            bits &= if first + length == 64 { 0 } else { u64::MAX << (first + length) };
            let start = word as u32 * 64 + first;
            match into.last_mut() {
                Some(last) if start - last.end <= gap => last.end = start + length,
                _ => into.push(start..start + length),
            }
        }
    }
}

/// At least as large as anything the matrix stretches, and exact when it only scales and turns.
fn largest_scale(matrix: &Affine3) -> f32 {
    let m = matrix.matrix3;
    let squares = m.transpose() * m;
    let row = |v: Vec3| v.abs().element_sum();
    row(squares.x_axis).max(row(squares.y_axis)).max(row(squares.z_axis)).sqrt()
}

fn forward(matrix: &Affine3) -> Vec3 {
    (-matrix.matrix3.z_axis).normalize_or(Vec3::NEG_Z)
}

fn rgb(color: Color, strength: f32) -> [f32; 3] {
    let c = color.linear();
    [c.r, c.g, c.b].map(|v| v * strength)
}

fn packed(color: Color) -> u32 {
    let c = color.linear().clamped();
    u32::from_le_bytes([c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8))
}

/// 0 stands for no tint.
fn tint_of(color: Color) -> u32 {
    match packed(color) {
        u32::MAX => 0,
        // Black that can't be seen through anyway would look like none.
        0 => 1 << 24,
        tint => tint,
    }
}

fn wind_of(from: &WorldEnvironment3D, time: f64) -> Wind {
    let direction = glam::Vec2::from_angle(from.wind_direction.to_radians());
    Wind { direction, strength: from.wind_strength, time }
}

/// Where the x axis of an instance points to on the ground, in 64ths of a turn.
fn turn(matrix: &Affine3) -> u32 {
    let axis = matrix.matrix3.x_axis;
    (axis.z.atan2(axis.x) / std::f32::consts::TAU * 64.0).round() as i32 as u32 & 63
}

fn sky_flags(from: &WorldEnvironment3D) -> u32 {
    match from.sky {
        Sky3D::None => SKY_NONE,
        Sky3D::Atmosphere => SKY_ATMOSPHERE,
        Sky3D::Color => SKY_COLOR | (packed(from.sky_color) & 0xff_ffff) << SKY_COLOR_SHIFT,
    }
}

fn environment_of(from: &WorldEnvironment3D) -> GpuEnvironment {
    GpuEnvironment {
        sky_intensity: from.sky_intensity,
        // The renderer counts in the radiance that comes from each direction.
        ambient: rgb(from.ambient, from.ambient_intensity / std::f32::consts::PI),
        gi_intensity: from.gi_intensity,
        fog_color: rgb(from.fog_color, 1.0),
        fog_density: from.fog_density,
        fog_height: from.fog_height,
        fog_falloff: from.fog_falloff,
        fog_anisotropy: from.fog_anisotropy,
        exposure_bias: from.exposure_bias,
        gi_mode: match GiMode::from(from.gi) {
            GiMode::Off => GI_OFF,
            GiMode::Sky => GI_SKY,
            GiMode::Probes => GI_PROBES,
            GiMode::RadianceCache => GI_RADIANCE_CACHE,
        },
        tone_map: match from.tonemap {
            ToneMap3D::None => TONE_NONE,
            ToneMap3D::Aces => TONE_ACES,
            ToneMap3D::Agx => TONE_AGX,
        },
        ..Default::default()
    }
}

/// The one place that says how a view is drawn, for the running game, the published one and an editor alike: what the
/// host has, the scene's quality or that of a script instead of it, then the scene's look.
fn settings_of(request: &ViewRequest3D, look: Option<&WorldEnvironment3D>) -> Settings3D {
    let mut settings = request.settings.clone();
    let scene = look.map_or(Quality3D::Auto, |look| look.quality);
    let quality = if request.quality == Quality3D::Auto { scene } else { request.quality };
    quality.apply(&mut settings);
    if let Some(look) = look {
        apply_look(look, &mut settings);
    }
    if let Some(Detail3D { threshold_px, triangle_budget, detail_distance }) = request.detail {
        settings = Settings3D { threshold_px, triangle_budget, detail_distance, ..settings };
    }
    settings
}

/// What the scene decides although it is a setting of the view. A switch that is off in the settings stays
/// off.
fn apply_look(look: &WorldEnvironment3D, settings: &mut Settings3D) {
    settings.bloom &= look.bloom;
    settings.bloom_intensity = look.bloom_intensity;
    settings.bloom_threshold = look.bloom_threshold;
    settings.gtao &= look.ambient_occlusion;
    settings.taa &= look.antialiasing;
    settings.reflections &= look.reflections;
    settings.auto_exposure &= look.exposure == Exposure3D::Auto;
    settings.exposure_ev100 = look.exposure_ev100;
    settings.white_temperature = look.white_temperature;
    settings.white_tint = look.white_tint;
    // A scene may ask for less than the settings allow, not for more.
    settings.threshold_px = settings.threshold_px.max(look.detail_error);
    settings.triangle_budget = match (settings.triangle_budget, look.triangle_budget) {
        (0, budget) | (budget, 0) => budget,
        (allowed, wanted) => allowed.min(wanted),
    };
    if look.detail_distance > 0.0 && (settings.detail_distance <= 0.0 || look.detail_distance < settings.detail_distance) {
        settings.detail_distance = look.detail_distance;
    }
}

#[cfg(test)]
mod look_tests {
    use super::*;

    #[test]
    fn a_scene_asks_for_less_detail_and_not_for_more() {
        let after = |look: WorldEnvironment3D, settings: Settings3D| {
            let mut settings = settings;
            apply_look(&look, &mut settings);
            (settings.threshold_px, settings.triangle_budget, settings.detail_distance)
        };
        let of = |threshold_px, triangle_budget, detail_distance| Settings3D { threshold_px, triangle_budget, detail_distance, ..Default::default() };
        let look = WorldEnvironment3D { detail_error: 2.0, triangle_budget: 500, detail_distance: 40.0, ..Default::default() };
        assert_eq!(after(WorldEnvironment3D::default(), of(0.5, 700, 30.0)), (0.5, 700, 30.0));
        assert_eq!(after(look.clone(), of(1.0, 0, 0.0)), (2.0, 500, 40.0));
        assert_eq!(after(look, of(4.0, 300, 20.0)), (4.0, 300, 20.0));
    }

    #[test]
    fn a_script_goes_before_the_scene_and_the_scene_before_the_host() {
        let host = Settings3D { sw_max_px: Some(3.0), occlusion_culling: false, ..Default::default() };
        let of = |script, scene: Option<Quality3D>| {
            let request = ViewRequest3D { settings: host.clone(), quality: script, ..Default::default() };
            settings_of(&request, scene.map(|quality| WorldEnvironment3D { quality, ..Default::default() }).as_ref())
        };
        assert_eq!(of(Quality3D::Auto, None), host);
        assert_eq!(of(Quality3D::Auto, Some(Quality3D::Auto)), host);
        let same = |settings: Settings3D, quality: Settings3D| {
            // How the card draws stays the host's.
            assert_eq!(settings, Settings3D { sw_max_px: Some(3.0), occlusion_culling: false, ..quality });
        };
        same(of(Quality3D::Auto, Some(Quality3D::Performance)), Settings3D::low());
        let high = Settings3D { geometry_heap_bytes: 512 << 20, ..Settings3D::high() };
        same(of(Quality3D::Quality, Some(Quality3D::Performance)), high);
        same(of(Quality3D::Balanced, None), Settings3D::balanced());

        let look = WorldEnvironment3D {
            quality: Quality3D::Quality,
            ambient_occlusion: false,
            antialiasing: false,
            reflections: false,
            ..Default::default()
        };
        let detail = Some(Detail3D { threshold_px: 5.0, triangle_budget: 7, detail_distance: 9.0 });
        let settings = settings_of(&ViewRequest3D { detail, ..Default::default() }, Some(&look));
        assert!(!settings.gtao && !settings.taa && !settings.reflections);
        assert_eq!((settings.threshold_px, settings.triangle_budget, settings.detail_distance), (5.0, 7, 9.0));
        assert_eq!(settings.shadow_pool, Settings3D::high().shadow_pool);
    }
}

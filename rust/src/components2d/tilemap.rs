//! The layers of a map from Tiled, or of one that was painted in Hex. Art, lights and collision share one map generation.
use super::{SortKey, submit_paint};
use crate::assets2d::SceneAssets;
use glam::{Affine2, Vec2};
use horizon_graphics::{Filter, Image};
use horizon_scene::{CaptureContext, Captured, Component, Context, DrawContext};
use horizon_content::ReadAll as _;
use horizon_tilemap::{TileDrawOptions, TileMap, TileMapError};
use std::{
    collections::{BTreeMap, HashSet},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(feature = "effects")]
#[path = "tile_lighting.rs"]
pub(crate) mod lighting;

#[derive(Clone)]
#[derive(serde::Serialize, serde::Deserialize)]
struct Loaded {
    map: TileMap,
    images: BTreeMap<String, Image>,
    #[cfg(feature = "effects")]
    surfaces: BTreeMap<String, Image>,
    #[cfg(feature = "effects")]
    lighting: Rc<lighting::TileLighting>,
    #[cfg(feature = "effects")]
    source_key: (String, u64),
    parallax_origin: Vec2,
}

struct Art<'a>(&'a Loaded);
impl horizon_tilemap::TileImageResolver for Art<'_> {
    fn resolve(&mut self, path: &str) -> Option<Image> {
        self.0.images.get(path).cloned()
    }
    #[cfg(feature = "effects")]
    fn surface_map(&self, path: &str) -> Option<&Image> {
        self.0.surfaces.get(path)
    }
}
#[cfg(feature = "effects")]
fn siblings(path: &str) -> [String; 3] {
    let (stem, ext) = path
        .rsplit_once('.')
        .map_or((path, ""), |(s, _)| (s, &path[s.len()..]));
    let base = if stem.to_ascii_lowercase().ends_with("_albedo") {
        &stem[..stem.len() - 7]
    } else {
        stem
    };
    [
        format!("{base}_normal{ext}"),
        format!("{base}_ao{ext}"),
        format!("{base}_specular{ext}"),
    ]
}

struct Watch {
    scope: SceneAssets,
    listener: horizon_content::source::ListenerId,
    dirty: Arc<AtomicBool>,
    version: u64,
    /// The number of the last change in an editor that it knows of, and the one that its map is from.
    seen: u64,
    edit: u64,
    requested: String,
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.scope.assets().store().off_reloaded(self.listener);
    }
}
impl Watch {
    fn new(scope: &SceneAssets, path: &str, map: Option<&TileMap>) -> Self {
        let store = scope.assets().store();
        let mut files = HashSet::new();
        for file in std::iter::once(path)
            .chain(map.into_iter().flat_map(TileMap::dependencies))
            .chain(map.into_iter().flat_map(TileMap::image_paths))
        {
            let resolved = store.resolve_path(file);
            scope.assets().watch(&resolved);
            files.insert(resolved);
        }
        #[cfg(feature = "effects")]
        for path in map
            .into_iter()
            .flat_map(TileMap::image_paths)
            .flat_map(siblings)
        {
            let resolved = store.resolve_path(&path);
            scope.assets().watch(&resolved);
            files.insert(resolved);
        }
        let dirty = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&dirty);
        let source = store.source();
        let listener = store.on_reloaded(Arc::new(move |changed| {
            if files.contains(&source.resolve_path(changed)) {
                flag.store(true, Ordering::Release);
            }
        }));
        Self {
            scope: scope.clone(),
            listener,
            dirty,
            version: store.version(),
            seen: scope.assets().edits(),
            edit: scope.assets().edit_of(path),
            requested: path.into(),
        }
    }
}

/// A map of Tiled, or one that was painted, `cave.tiles.hor`.
fn read(scope: &SceneAssets, path: &str) -> Result<TileMap, TileMapError> {
    let source = scope.assets().store().source();
    if !path.to_ascii_lowercase().ends_with(".tiles.hor") {
        return TileMap::load_from_content(source.as_ref(), path);
    }
    let path = source.resolve_path(path);
    let text = match scope.assets().unwritten(&path) {
        Some(text) => text,
        None => source.read_text(&path).map_err(|error| TileMapError::Io(format!("{path}: {error}")))?.into(),
    };
    TileMap::read_painted(&text, &path)
}

/// A translation-only, Y-up map with separately sorted foreground layers.
/// Edits, content changes and translation are committed at the next fixed tick.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct TileMapComponent {
    pub asset_path: String,
    pub origin: Vec2,
    pub parallax_origin: Option<Vec2>,
    pub opacity: f32,
    pub snap_parallax: bool,
    pub layer: i32,
    pub order: i32,
    pub foreground_layer: i32,
    pub collision: bool,
    pub cast_shadows: bool,
    pub silhouette_shadows: bool,
    /// None inherits the corresponding TMX property on every reload.
    pub geometry_occlusion: Option<bool>,
    pub geometry_occlusion_reach: Option<f32>,
    pub geometry_occlusion_strength: Option<f32>,
    pub emit_lights: bool,
    pub animation_speed: f32,
    loaded: Option<Rc<Loaded>>,
    #[serde(skip)]
    watch: Option<Watch>,
    error: Option<String>,
    rebuild: bool,
    #[cfg(feature = "gameplay")]
    bodies: Vec<horizon_physics2d::BodyHandle>,
    #[cfg(feature = "gameplay")]
    attached: bool,
}
impl Default for TileMapComponent {
    fn default() -> Self {
        Self {
            asset_path: String::new(),
            origin: Vec2::ZERO,
            parallax_origin: None,
            opacity: 1.,
            snap_parallax: false,
            layer: -1,
            order: 0,
            foreground_layer: 1,
            collision: false,
            cast_shadows: true,
            silhouette_shadows: true,
            geometry_occlusion: None,
            geometry_occlusion_reach: None,
            geometry_occlusion_strength: None,
            emit_lights: true,
            animation_speed: 1.,
            loaded: None,
            watch: None,
            error: None,
            rebuild: true,
            #[cfg(feature = "gameplay")]
            bodies: Vec::new(),
            #[cfg(feature = "gameplay")]
            attached: false,
        }
    }
}
impl TileMapComponent {
    pub fn load(scope: &SceneAssets, path: &str) -> Result<Self, String> {
        let mut result = Self {
            asset_path: path.into(),
            ..Self::default()
        };
        result.resolve(scope)?;
        result.snap_parallax = result.map().unwrap().snap_parallax;
        Ok(result)
    }
    pub fn map(&self) -> Option<&TileMap> {
        self.loaded.as_ref().map(|v| &v.map)
    }
    pub fn last_error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    /// Retry the current content path without discarding the last good map.
    pub fn request_reload(&self) {
        if let Some(watch) = &self.watch {
            watch.dirty.store(true, Ordering::Release);
        }
    }
    pub fn set_tile(
        &mut self,
        layer: usize,
        x: i32,
        y: i32,
        gid: u32,
        flip: horizon_tilemap::TileFlip,
    ) -> bool {
        let Some(data) = self.loaded.as_mut() else {
            return false;
        };
        let data = Rc::make_mut(data);
        if gid != 0 && data.map.tile_ref(gid).is_none() {
            return false;
        }
        let Some(layer) = data.map.layers.get_mut(layer) else {
            return false;
        };
        if !layer.set_tile(x, y, gid, flip) {
            return false;
        }
        self.rebuild = true;
        true
    }
    /// Puts a kind of tile into a cell of a painted map, or nothing, both counted as in its file. `false` if there is no
    /// such layer or kind, or the map is from Tiled.
    pub fn put(&mut self, layer: usize, x: i32, y: i32, sign: Option<char>) -> bool {
        let Some(data) = self.loaded.as_mut() else { return false };
        if data.map.painted_at(layer, x, y) == sign && layer < data.map.layers.len() {
            return true;
        }
        let is_done = Rc::make_mut(data).map.put(layer, x, y, sign);
        self.rebuild |= is_done;
        is_done
    }

    /// Takes a file that was changed right away, and not in the next tick, so that a game that is paused shows it. The
    /// walls follow in the tick. Whether there was a change, or what is wrong with it.
    pub(crate) fn catch_up(&mut self) -> Result<bool, String> {
        let is_behind = |watch: &&Watch| watch.dirty.load(Ordering::Acquire);
        let Some(scope) = self.watch.as_ref().filter(is_behind).map(|watch| watch.scope.clone()) else { return Ok(false) };
        let done = self.resolve(&scope);
        self.error = done.clone().err();
        #[cfg(feature = "effects")]
        if done.is_ok() {
            self.prepare_lighting();
        }
        done.map(|()| true)
    }

    pub(crate) fn resolve(&mut self, scope: &SceneAssets) -> Result<(), String> {
        if scope.is_released() {
            return Err("the scene assets were unloaded".into());
        }
        #[cfg(feature = "effects")]
        let source = scope.assets().store().source();
        let mut map = match read(scope, &self.asset_path) {
            Ok(map) => map,
            Err(e) => {
                self.watch = Some(Watch::new(scope, &self.asset_path, None));
                self.error = Some(e.to_string());
                return Err(e.to_string());
            }
        };
        self.watch = Some(Watch::new(scope, &self.asset_path, Some(&map)));
        if let Some(before) = self.loaded.as_ref().filter(|before| before.map.path == map.path) {
            map.keep_changes_of(&before.map);
        }
        let mut images = BTreeMap::new();
        for path in map.image_paths() {
            if !images.contains_key(path) {
                images.insert(
                    path.to_owned(),
                    scope
                        .image(path, Filter::Nearest)
                        .map_err(|e| e.to_string())?,
                );
            }
        }
        #[cfg(feature = "effects")]
        let mut surfaces = BTreeMap::new();
        #[cfg(feature = "effects")]
        for (path, image) in &images {
            let [normal, ao, specular] = siblings(path);
            let read = |p: &str| {
                source
                    .exists(p)
                    .then(|| scope.image(p, Filter::Nearest))
                    .transpose()
                    .map_err(|e| e.to_string())
            };
            let (normal, ao) = (read(&normal)?, read(&ao)?);
            let strength = map.properties.get_float("OcclusionMapStrength", 1.);
            let packed = if let Some(shine) = read(&specular)? {
                image.surface_map_with_specular(normal.as_ref(), ao.as_ref(), strength, &shine)
            } else if normal.is_some() || ao.is_some() {
                image.surface_map(normal.as_ref(), ao.as_ref(), strength)
            } else {
                continue;
            };
            surfaces.insert(path.clone(), packed.map_err(|e| e.to_string())?);
        }
        self.loaded = Some(Rc::new(Loaded {
            #[cfg(feature = "effects")]
            surfaces,
            parallax_origin: map.parallax_origin,
            map,
            images,
            #[cfg(feature = "effects")]
            lighting: Rc::default(),
            #[cfg(feature = "effects")]
            source_key: (
                scope.assets().store().find(&self.asset_path).key,
                scope.assets().tile_cache().generation,
            ),
        }));
        self.rebuild = true;
        self.error = None;
        Ok(())
    }
    /// Prepare the current tile silhouettes and geometry image ahead of first draw.
    /// CPU only. Loading and subsequent edits still commit physics on the fixed step.
    #[cfg(feature = "effects")]
    pub fn prepare_lighting(&mut self) -> bool {
        let (Some(data), Some(watch)) = (&mut self.loaded, &self.watch) else {
            return false;
        };
        let data = Rc::make_mut(data);
        data.lighting = Rc::new(lighting::TileLighting::build(
            watch.scope.assets(),
            &data.source_key,
            &data.map,
            &data.images,
            self.silhouette_shadows,
            (
                self.geometry_occlusion,
                self.geometry_occlusion_reach,
                self.geometry_occlusion_strength,
            ),
        ));
        true
    }
    fn refresh(&mut self, ctx: &mut Context<'_>, dt: f32) {
        let retry = if let Some(watch) = &mut self.watch {
            let version = watch.scope.assets().store().version();
            let edits = watch.scope.assets().edits();
            // A game that went back in time may have a map from before the last stroke.
            let is_old = watch.seen != edits && watch.edit != watch.scope.assets().edit_of(&watch.requested);
            watch.seen = edits;
            let changed = watch.dirty.swap(false, Ordering::AcqRel)
                || watch.requested != self.asset_path
                || watch.version != version
                || is_old;
            if changed {
                watch.requested.clone_from(&self.asset_path);
                watch.version = version;
            }
            changed.then(|| watch.scope.clone())
        } else {
            ctx.resources
                .get::<SceneAssets>()
                .cloned()
                .filter(|_| !self.asset_path.is_empty() && self.error.is_none())
        };
        if let Some(scope) = retry
            && let Err(e) = self.resolve(&scope)
        {
            self.error = Some(e);
        }
        let Some(data) = self.loaded.as_mut() else {
            return;
        };
        let data = Rc::make_mut(data);
        let target = ctx.world_position() + self.origin + data.map.corner();
        let shift = target - data.map.origin;
        data.map.relocate(shift);
        data.map.parallax_origin = target + self.parallax_origin.unwrap_or(data.parallax_origin);
        data.map.snap_parallax = self.snap_parallax;
        data.map.update(dt * self.animation_speed.max(0.));
        #[cfg(feature = "effects")]
        let geometry = (
            self.geometry_occlusion,
            self.geometry_occlusion_reach,
            self.geometry_occlusion_strength,
        );
        #[cfg(feature = "effects")]
        if self.rebuild
            || data.lighting.overrides != geometry
            || data.lighting.silhouette != self.silhouette_shadows
            || data.lighting.changed(&data.map, &data.images)
        {
            data.lighting = Rc::new(lighting::TileLighting::build(
                self.watch
                    .as_ref()
                    .expect("loaded maps retain a watch")
                    .scope
                    .assets(),
                &data.source_key,
                &data.map,
                &data.images,
                self.silhouette_shadows,
                geometry,
            ));
        }
        #[cfg(feature = "gameplay")]
        if self.collision || self.attached {
            let physics = &mut ctx
                .resources
                .get_or_default::<horizon_physics2d::PhysicsWorld2D>()
                .world;
            if self.rebuild || self.collision != self.attached {
                for id in self.bodies.drain(..) {
                    physics.remove_body(id);
                }
                if self.collision {
                    self.bodies = data.map.attach_static_colliders_to_physics2d(physics, None);
                }
                self.attached = self.collision;
            } else if shift != Vec2::ZERO {
                for id in &self.bodies {
                    if let Some(body) = physics.body_mut(*id) {
                        body.set_position(body.position() + shift);
                    }
                }
            }
        }
        self.rebuild = false;
    }
}
impl Component for TileMapComponent {
    fn initialize(&mut self, ctx: &mut Context<'_>) {
        self.refresh(ctx, 0.);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.refresh(ctx, dt);
    }
    fn removed(&mut self, _: horizon_scene::EntityId, _resources: &mut horizon_scene::Resources) {
        self.watch = None;
        self.loaded = None;
        #[cfg(feature = "gameplay")]
        if let Some(physics) = _resources.get_mut::<horizon_physics2d::PhysicsWorld2D>() {
            for id in self.bodies.drain(..) {
                physics.world.remove_body(id);
            }
        }
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        self.paint(ctx, Self::camera(ctx.resources));
    }

    /// Keeps the map as loaded, shared and never copied, with the camera it is culled and
    /// parallaxed against and the options that decide how it lights and sorts. A reload
    /// later leaves the held frame the art it was held with.
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        self.loaded.as_ref()?;
        let camera = Self::camera(ctx.resources);
        let held = self.frozen();
        Some(Captured::new(move |ctx| held.paint(ctx, camera)))
    }
}

impl TileMapComponent {
    fn camera(resources: &horizon_scene::Resources) -> Option<horizon_camera::Camera2D> {
        resources
            .get::<crate::scene2d::DrawCamera>()
            .map(|v| v.0)
            .or_else(|| {
                resources
                    .get::<horizon_camera::ActiveCamera2D>()
                    .map(|v| v.camera)
            })
    }

    /// What drawing reads, without the file watch, the error, the bodies or anything else
    /// that only loading and updating use.
    fn frozen(&self) -> Self {
        Self {
            origin: self.origin,
            parallax_origin: self.parallax_origin,
            opacity: self.opacity,
            snap_parallax: self.snap_parallax,
            layer: self.layer,
            order: self.order,
            foreground_layer: self.foreground_layer,
            cast_shadows: self.cast_shadows,
            silhouette_shadows: self.silhouette_shadows,
            geometry_occlusion: self.geometry_occlusion,
            geometry_occlusion_reach: self.geometry_occlusion_reach,
            geometry_occlusion_strength: self.geometry_occlusion_strength,
            emit_lights: self.emit_lights,
            animation_speed: self.animation_speed,
            loaded: self.loaded.clone(),
            ..Self::default()
        }
    }

    fn paint(&self, ctx: &mut DrawContext<'_>, camera: Option<horizon_camera::Camera2D>) {
        let Some(data) = &self.loaded else { return };
        let shift = ctx.transform.position + self.origin + data.map.corner() - data.map.origin;
        let mut options = TileDrawOptions::default().with_opacity(self.opacity);
        if let Some(camera) = camera {
            options = options
                .with_view(camera.clip_bounds().translate(-shift))
                .with_camera_center(camera.shown_position() - shift);
        }
        #[cfg(feature = "effects")]
        if let Some(frame) = ctx.frame.downcast_mut::<crate::Frame>()
            && let Some((lights, _)) = &mut frame.lighting
        {
            data.lighting.apply(
                &data.map,
                lights,
                self,
                shift,
                options.camera_center.unwrap_or(data.map.parallax_origin),
            );
        }
        for (foreground, layer) in [(false, self.layer), (true, self.foreground_layer)] {
            let key = SortKey::new(layer, self.order).with_z(ctx.transform.z_offset);
            let data = Rc::clone(data);
            submit_paint(ctx, key, move |canvas| {
                canvas.transformed(Affine2::from_translation(shift), |canvas| {
                    #[cfg(feature = "effects")]
                    if !foreground && let Some(geometry) = &data.lighting.geometry {
                        canvas.geometry_occlusion(
                            geometry,
                            horizon_core::Rect::from_min_size(data.map.origin, data.map.size()),
                        );
                    }
                    data.map.draw_to_canvas(
                        canvas,
                        &mut Art(&data),
                        options.with_foreground(Some(foreground)),
                    );
                })
            });
        }
    }
}

#[cfg(all(test, feature = "effects", feature = "gameplay"))]
mod tests {
    use super::*;
    use crate::{Frame, assets2d::Assets2D};
    use horizon_content::{ContentStore, MemorySource};
    use horizon_lighting::Lighting2D;
    use horizon_physics2d::PhysicsWorld2D;
    use horizon_scene::World;
    const ROOM: &[u8] =
        br#"<map orientation="orthogonal" width="2" height="1" tilewidth="8" tileheight="8">
      <objectgroup name="floor"><properties>
        <property name="Collidable" type="bool" value="true"/>
        <property name="BlocksLight" type="bool" value="true"/>
        <property name="Emissive" type="float" value="0.7"/>
      </properties><object id="1" x="0" y="0" width="8" height="8"/></objectgroup>
    </map>"#;
    #[test]
    fn tile_companions_share_the_albedo_stem_and_extension() {
        assert_eq!(
            siblings("maps/Stone_ALBEDO.png"),
            [
                "maps/Stone_normal.png",
                "maps/Stone_ao.png",
                "maps/Stone_specular.png"
            ]
        );
    }

    #[test]
    fn moving_reloading_and_removing_a_room_keeps_one_generation() {
        let source = || Arc::new(MemorySource::from_embedded(&[("room.tmx", ROOM)]).unwrap());
        let store = Arc::new(ContentStore::new(source()));
        let assets = Assets2D::new(store.clone());
        let mut world = World::new();
        let scope = SceneAssets::install(&mut world, &assets, "room");
        let mut component = TileMapComponent::load(&scope, "room.tmx").unwrap();
        component.collision = true;
        let id = world.spawn("room");
        let handle = world.add(id, component).unwrap();
        let physical = |world: &World| {
            let physics = world.resources.get::<PhysicsWorld2D>().unwrap();
            assert_eq!(physics.world.bodies().count(), 1);
            physics.world.bodies().next().unwrap().position()
        };
        let lit = |world: &mut World| {
            let mut frame = Frame {
                lighting: Some((Lighting2D::default(), Default::default())),
                ..Frame::default()
            };
            world.draw(&mut frame);
            let lights = frame.lighting.unwrap().0;
            assert_eq!((lights.occluders.len(), lights.emissive.len()), (1, 1));
            (
                lights.occluders[0].rect.center(),
                lights.emissive[0].position,
            )
        };
        world.initialize_all();
        let before = physical(&world);
        let (shadow, lamp) = lit(&mut world);
        let delta = Vec2::new(31., -2.);
        world.set_world_position(id, delta);
        world.fixed_update(0.1);
        assert_eq!(physical(&world), before + delta);
        assert_eq!(lit(&mut world), (shadow + delta, lamp + delta));
        store.install(Arc::new(MemorySource::new()));
        world.fixed_update(0.1);
        assert!(
            world
                .get::<TileMapComponent>(id)
                .unwrap()
                .last_error()
                .is_some()
        );
        assert_eq!(physical(&world), before + delta);
        store.install(source());
        world.fixed_update(0.1);
        assert!(
            world
                .get::<TileMapComponent>(id)
                .unwrap()
                .last_error()
                .is_none()
        );
        assert_eq!(physical(&world), before + delta);
        assets.reload("room.tmx");
        world.fixed_update(0.1);
        assert_eq!(physical(&world), before + delta);
        assert_eq!(lit(&mut world), (shadow + delta, lamp + delta));
        world.remove(handle);
        assert_eq!(
            world
                .resources
                .get::<PhysicsWorld2D>()
                .unwrap()
                .world
                .bodies()
                .count(),
            0
        );
        let mut frame = Frame {
            lighting: Some((Lighting2D::default(), Default::default())),
            ..Frame::default()
        };
        world.draw(&mut frame);
        let lights = frame.lighting.unwrap().0;
        assert!(lights.occluders.is_empty() && lights.emissive.is_empty());
    }

    const CAVE: &str = "tiles {
    size: (8, 8),
    sets: { cave: { image: \"cave.png\", kinds: { \"#\": { tile: (0, 0), solid: true }, \"~\": { tile: (1, 0) } } } },
    layers: {
        ground: { at: (-1, 0), rows: [\"#.~\", \"###\"] },
        walls: { visible: false, at: (4, 0), rows: [\"#\"] },
    },
}
";

    /// Somebody paints while the game runs, the text comes from the editor and the file follows later.
    #[test]
    fn a_painted_map_follows_its_editor_and_keeps_what_a_script_did() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(16, 8, image::Rgba([255; 4])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let source = |text: &str| {
            let files = [("cave.tiles.hor", text.as_bytes().to_vec()), ("cave.png", png.get_ref().clone())];
            Arc::new(MemorySource::from_entries(files.map(|(path, bytes)| (path.to_owned(), bytes))).unwrap())
        };
        let store = Arc::new(ContentStore::new(source(CAVE)));
        let assets = Assets2D::new(store.clone());
        let mut world = World::new();
        let scope = SceneAssets::install(&mut world, &assets, "cave");
        let id = world.spawn("cave");
        world.set_world_position(id, Vec2::new(100., 200.));
        let map = TileMapComponent { collision: true, ..TileMapComponent::load(&scope, "cave.tiles.hor").unwrap() };
        world.add(id, map).unwrap();
        world.initialize_all();
        let is_wall = |world: &World, x: f32, y: f32| {
            let physics = &world.resources.get::<PhysicsWorld2D>().unwrap().world;
            let point = Vec2::new(100., 200.) + Vec2::new(x + 0.5, y + 0.5) * 8.;
            !physics.overlap_point(point, u32::MAX, true).is_empty()
        };
        let at = |world: &World, x, y| world.get::<TileMapComponent>(id).unwrap().map().unwrap().painted_at(0, x, y);
        assert!(is_wall(&world, -1., 0.) && is_wall(&world, 1., -1.) && is_wall(&world, 4., 0.) && !is_wall(&world, 0., 0.));

        // A script digs a hole, and then somebody paints a wall, first in a game that stands still.
        assert!(world.get_mut::<TileMapComponent>(id).unwrap().put(0, -1, 0, None));
        assets.edited("cave.tiles.hor", &CAVE.replace("#.~", "###"));
        world.get_mut::<TileMapComponent>(id).unwrap().catch_up().unwrap();
        assert_eq!([-1, 0, 1].map(|x| at(&world, x, 0)), [None, Some('#'), Some('#')]);
        world.fixed_update(0.1);
        assert!(!is_wall(&world, -1., 0.) && is_wall(&world, 0., 0.) && is_wall(&world, 4., 0.));

        // What can't be read changes nothing.
        assets.edited("cave.tiles.hor", &CAVE.replace("#.~", "#?~"));
        let wrong = world.get_mut::<TileMapComponent>(id).unwrap().catch_up().unwrap_err();
        assert!(wrong.contains("line 5") && wrong.contains('?'), "{wrong}");
        world.fixed_update(0.1);
        assert_eq!(at(&world, 0, 0), Some('#'));

        // Then the file is written, with something else in it.
        store.install(source(&CAVE.replace("#.~", "~.~")));
        assets.written("cave.tiles.hor");
        assets.reload("cave.tiles.hor");
        world.fixed_update(0.1);
        assert_eq!([-1, 0, 1].map(|x| at(&world, x, 0)), [Some('~'), None, Some('~')]);
    }

    /// A held room keeps the map it was loaded with, shared, and the light it cast, where it was,
    /// whatever the room becomes: moved, reloaded to nothing and then removed.
    #[test]
    fn a_held_room_keeps_its_lights_and_place_when_the_room_moves_reloads_and_goes() {
        let source = || Arc::new(MemorySource::from_embedded(&[("room.tmx", ROOM)]).unwrap());
        let store = Arc::new(ContentStore::new(source()));
        let assets = Assets2D::new(store.clone());
        let mut world = World::new();
        let scope = SceneAssets::install(&mut world, &assets, "room");
        let id = world.spawn("room");
        let handle = world
            .add(id, TileMapComponent::load(&scope, "room.tmx").unwrap())
            .unwrap();
        world.initialize_all();
        let lights = |frame: Frame| {
            let lights = frame.lighting.unwrap().0;
            assert_eq!((lights.occluders.len(), lights.emissive.len()), (1, 1));
            (
                lights.occluders[0].rect.center(),
                lights.emissive[0].position,
            )
        };
        let lit = || Frame {
            lighting: Some((Lighting2D::default(), Default::default())),
            ..Frame::default()
        };
        let mut live = lit();
        world.draw(&mut live);
        let (shadow, lamp) = lights(live);
        let held = world.hold_frame();
        assert_eq!(held.component_count(), 1);

        let delta = Vec2::new(31., -2.);
        world.set_world_position(id, delta);
        world.fixed_update(0.1);
        store.install(Arc::new(MemorySource::new()));
        world.fixed_update(0.1);
        assert!(world.get::<TileMapComponent>(id).unwrap().last_error().is_some());
        world.remove(handle);
        let mut moved = lit();
        world.draw(&mut moved);
        assert!(moved.lighting.unwrap().0.occluders.is_empty());

        let replay = || {
            let mut frame = lit();
            super::super::draw_held(&held, &world.resources, &mut frame, 1.0);
            lights(frame)
        };
        assert_eq!(replay(), (shadow, lamp));
        assert_eq!(replay(), (shadow, lamp), "as often as it is drawn");
    }
}


#[derive(serde::Serialize, serde::Deserialize)]
struct WatchState {
    requested: String,
    version: u64,
    edit: u64,
    dirty: bool,
}

pub(super) fn register_snapshot_codec(
    codecs: &mut horizon_scene::SnapshotCodecs,
    scope: Option<SceneAssets>,
) -> Result<(), horizon_scene::SnapshotError> {
    use horizon_scene::{decode_snapshot_state, encode_snapshot_state};
    let allow_watch = scope.is_some();
    codecs.component("horizon.tilemap-2d/2", move |value: &TileMapComponent| {
        if value.watch.is_some() && !allow_watch {
            return Err("a watched tilemap needs its asset scope for restoration".into());
        }
        let watch = value.watch.as_ref().map(|watch| WatchState {
            requested: watch.requested.clone(),
            version: watch.version,
            edit: watch.edit,
            dirty: watch.dirty.load(Ordering::Acquire),
        });
        encode_snapshot_state(&(value, watch))
    }, move |bytes| {
        let (mut value, watch): (TileMapComponent, Option<WatchState>) = decode_snapshot_state(bytes)?;
        if let Some(state) = watch {
            let scope = scope.as_ref().filter(|scope| !scope.is_released())
                .ok_or("tilemap asset scope is unavailable")?;
            let mut watch = Watch::new(scope, &state.requested, value.map());
            watch.version = state.version;
            (watch.seen, watch.edit) = (0, state.edit);
            watch.dirty.store(state.dirty, Ordering::Release);
            value.watch = Some(watch);
        }
        Ok(value)
    })?;
    Ok(())
}

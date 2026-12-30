//! Ground of up to four layers, such as earth, gravel, cobbles and grass, on one mesh. Where two of them meet the higher
//! one wins, so grass and sand fill the joints between stones first.
//!
//! A [`Terrain3D`] takes the place of a material of the mesh beside it, and each [`TerrainLayer3D`] on the same entity is
//! one layer. A picture says where they lie, see [`Terrain3D::mask`]. [`GroundPaint`] is that picture while an editor
//! paints it.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use glam::{Affine3, Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

use super::roads::{Covered, Strip};
use super::{AssetPath, MeshShapes3D, Mesh3D};
use crate::assets2d::ComponentNames;
use crate::assets3d::TextureSource;
use crate::graphics::{Filter, Image};
use crate::nature::SurfaceType;
use crate::physics3d::{self, Physics3D};
use crate::render3d::nanite::CollisionMesh;
use crate::scene::{ComponentId, Entity, EntityId, SeenChanges, World};

/// Lays up to four materials over the mesh beside it, each a `TerrainLayer3D` of the same entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Terrain3D {
    /// Name of the slot of the model that gets the ground. Empty for the first one.
    pub slot: String,
    /// Picture that says where each layer lies: red, green and blue for the layers of these names, and black for the
    /// base. To the right is along x, and down is along z.
    pub mask: AssetPath,
    /// Metres that the mask covers along x and z of the entity. It turns with the entity, but doesn't grow with its
    /// scale. With `heights` it is also how large the terrain is.
    pub size: Vec2,
    /// Where the middle of the mask is, in metres from the entity along its x and z. So several pieces can share one mask.
    pub center: Vec2,
    /// How hard the edge between two layers is, from 0 for soft to 1.
    pub sharpness: f32,
    /// Takes the colours of the vertices in place of the mask, for a model that was painted in another program.
    pub vertex_colors: bool,
    /// Folder with the heights of a terrain that is sculpted, such as `terrain/Island`. Then it is a surface of its own that
    /// things collide with, and needs no mesh beside it. Without a file in there it is flat.
    #[serde(default)]
    pub heights: AssetPath,
    /// Metres from one height to the next. Smaller ones show more and cost more.
    #[serde(default = "usual_cell")]
    pub cell: f32,
    /// Prevents the editor from sculpting the base. It can still work on another layer.
    #[serde(default)]
    pub base_locked: bool,
}

fn usual_cell() -> f32 {
    0.5
}

impl Default for Terrain3D {
    fn default() -> Self {
        Self {
            slot: String::new(),
            mask: AssetPath::default(),
            size: Vec2::splat(20.0),
            center: Vec2::ZERO,
            sharpness: 0.7,
            vertex_colors: false,
            heights: AssetPath::default(),
            cell: usual_cell(),
            base_locked: false,
        }
    }
}

/// A sparse difference to the heights of the terrain on the same entity.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerrainEditLayer3D {
    /// Folder of height differences, in metres at the terrain's grid spacing.
    pub heights: AssetPath,
    /// From 0 for no change to 1 for the whole difference.
    pub strength: f32,
    /// Prevents the editor from sculpting this layer.
    pub locked: bool,
    /// Includes the layer in the terrain shown and played.
    pub visible: bool,
}

impl Default for TerrainEditLayer3D {
    fn default() -> Self {
        Self { heights: AssetPath::default(), strength: 1.0, locked: false, visible: true }
    }
}

pub const MAX_TERRAIN_EDIT_LAYERS: usize = 8;

/// Where a layer lies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GroundPart3D {
    /// Wherever no other layer does.
    #[default]
    Base,
    Red,
    Green,
    Blue,
}

const PARTS: [GroundPart3D; 4] = [GroundPart3D::Base, GroundPart3D::Red, GroundPart3D::Green, GroundPart3D::Blue];

/// One layer of the `Terrain3D` beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TerrainLayer3D {
    /// Where it lies: the base wherever nothing is painted, the others where the mask has their colour. Of two layers
    /// with the same one the first counts.
    pub paint: GroundPart3D,
    /// What it is made of. Its weight, its grip, the sound of a step on it and how it looks in the rain go by that. `Auto`
    /// goes by a word in the name of the component.
    #[serde(default)]
    pub surface: SurfaceType,
    /// Colour of the surface, multiplied with its map.
    pub base_color: Vec4,
    /// 0 mirrors, 1 is dull.
    pub roughness: f32,
    /// How deep the bumps of the normal map look. 0 for a flat surface.
    pub normal_strength: f32,
    /// Metres that one repeat of the pictures covers.
    pub tile_size: f32,
    /// How much its height counts where it meets another layer. At 0 it is flat.
    pub height: f32,
    /// How much its brightness and hue change over many metres, so that nobody sees the pictures repeat. 0 for not at all.
    pub variation: f32,
    /// Whether the pictures are moved about in patches, so that nobody sees them repeat. Not for what lies in rows, such as
    /// cobbles or planks.
    pub scatter: bool,
    /// 4 if each map holds 2 x 2 images of the same kind of ground, which come one after the other in patches of a few metres. The one
    /// on the top left lies on about half of the ground. Each has a border of 1/64 of its width that repeats its other side. They are
    /// laid on from above, so this is nothing for a steep rock. 1 for maps with one image.
    #[serde(default = "one_variant")]
    pub variants: u32,
    /// It also lies on ground of the base that is steeper than this, in degrees, without anybody painting it there. 0 for only
    /// where it is painted.
    #[serde(default)]
    pub slope_min: f32,
    /// It also lies on ground of the base from this height of the world on, in metres, as snow does on mountains. With `slope_min`
    /// only where it is that steep as well. 0 for both altitudes for every height.
    #[serde(default)]
    pub altitude_min: f32,
    /// The height of the world where that ends, in metres, as for sand at the sea. One below `altitude_min` for no upper end.
    #[serde(default)]
    pub altitude_max: f32,
    /// Picture with the colour of the surface.
    pub base_color_map: AssetPath,
    /// Picture with the bumps of the surface.
    pub normal_map: AssetPath,
    /// Picture with occlusion in red, roughness in green and metallic in blue.
    pub orm_map: AssetPath,
    /// Grey picture of how high each spot is, white for the highest. Without one the layer is flat.
    pub height_map: AssetPath,
}

fn one_variant() -> u32 {
    1
}

impl Default for TerrainLayer3D {
    fn default() -> Self {
        Self {
            paint: GroundPart3D::Base,
            surface: SurfaceType::Auto,
            base_color: Vec4::ONE,
            roughness: 1.0,
            normal_strength: 1.0,
            tile_size: 2.0,
            height: 1.0,
            variation: 1.0,
            scatter: true,
            variants: 1,
            slope_min: 0.0,
            altitude_min: 0.0,
            altitude_max: 0.0,
            base_color_map: AssetPath::default(),
            normal_map: AssetPath::default(),
            orm_map: AssetPath::default(),
            height_map: AssetPath::default(),
        }
    }
}

impl TerrainLayer3D {
    /// How much the normal of the ground points up where this layer begins by itself and where it lies whole. Both are 0 if it
    /// only lies where it is painted.
    pub(crate) fn steep(&self) -> [f32; 2] {
        if self.paint == GroundPart3D::Base || !(self.slope_min > 0.0) {
            return [0.0; 2];
        }
        [-SLOPE_EDGE, SLOPE_EDGE].map(|more| (self.slope_min + more).clamp(0.0, 89.0).to_radians().cos())
    }

    /// The heights of the world where this layer begins by itself, where it lies whole, where it begins to end and where it is over.
    /// `None` if it asks for no height.
    fn altitudes(&self) -> Option<[f32; 4]> {
        let (low, high) = (self.altitude_min, self.altitude_max);
        if self.paint == GroundPart3D::Base || !(low.is_finite() && high.is_finite()) || (low == 0.0 && high == 0.0) {
            return None;
        }
        let high = if high > low { high } else { low + NO_END };
        let edge = ((high - low) * 0.25).min(ALTITUDE_EDGE);
        Some([low - edge, low + edge, high - edge, high + edge])
    }

    pub(crate) fn rule(&self) -> GroundRule {
        GroundRule { steep: self.steep(), altitudes: self.altitudes() }
    }

    /// The same as [`altitudes`](Self::altitudes) for the renderer: the middle of both edges and how wide they are to each side, which
    /// is 0 if it asks for no height.
    pub(crate) fn altitude_numbers(&self) -> [f32; 3] {
        self.altitudes().map_or([0.0; 3], |[begins, whole, ends, over]| [(begins + whole) * 0.5, (ends + over) * 0.5, (whole - begins) * 0.5])
    }

    /// The ORM map with the heights and what the bumps do from afar, as the renderer wants it. Without both it is the file as it is.
    pub(crate) fn surface_map(&self) -> Option<TextureSource> {
        TextureSource::surface(&self.orm_map, &self.height_map, &self.normal_map).map(|source| self.with_variants(source))
    }

    /// One of its other maps, as the renderer wants it. `None` for an empty path.
    pub(crate) fn map(&self, path: &AssetPath) -> Option<TextureSource> {
        (!path.is_empty()).then(|| self.with_variants(TextureSource::File(path.clone())))
    }

    pub(crate) fn has_variants(&self) -> bool {
        self.variants == 4
    }

    fn with_variants(&self, source: TextureSource) -> TextureSource {
        if self.has_variants() { TextureSource::Variants(Box::new(source)) } else { source }
    }
}

/// Degrees to both sides of `slope_min` in which a layer comes in, so grass runs out in tufts over the rock.
const SLOPE_EDGE: f32 = 5.0;

/// Metres to both sides of a height in which a layer comes in.
const ALTITUDE_EDGE: f32 = 2.0;
/// Metres above `altitude_min` that no ground reaches.
const NO_END: f32 = 1.0e5;

/// Where a layer lies without anybody painting it there.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GroundRule {
    /// See [`TerrainLayer3D::steep`].
    steep: [f32; 2],
    altitudes: Option<[f32; 4]>,
}

fn smooth(part: f32) -> f32 {
    let part = part.clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

impl GroundRule {
    fn asks_for_slope(&self) -> bool {
        self.steep[0] > 0.0
    }

    /// How much of the base it takes at a height of the world, where the normal points up so much. A slope that nobody knows is none.
    fn takes(&self, height: f32, up: Option<f32>) -> f32 {
        let [from, whole] = self.steep;
        let slope = match up {
            _ if !self.asks_for_slope() => 1.0,
            Some(up) => smooth((from - up) / (from - whole).max(1e-4)),
            None => 0.0,
        };
        match self.altitudes {
            Some([begins, whole, ends, over]) => {
                let width = (whole - begins).max(1e-3);
                slope * smooth((height - begins) / width) * smooth((over - height) / (over - ends).max(1e-3))
            }
            None if self.asks_for_slope() => slope,
            None => 0.0,
        }
    }
}

/// What of the base goes to the layers that lie somewhere by themselves. `ruled_ground` in ground.wgsl does the same.
fn by_rules(mut shares: [f32; 4], rules: &[GroundRule; 4], height: f32, up: Option<f32>) -> [f32; 4] {
    for at in 1..4 {
        let taken = shares[0] * rules[at].takes(height, up);
        shares[0] -= taken;
        shares[at] += taken;
    }
    shares
}

/// Where a mask lies in the world, seen from above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundFrame {
    /// The middle of the mask, as x and z of the world.
    pub middle: Vec2,
    /// Where the mask's x goes. Its z is a quarter turn from there.
    pub along: Vec2,
}

impl GroundFrame {
    /// Metres from the middle of the mask along its x and z, of a place in the world.
    pub fn place(&self, at: Vec3) -> Vec2 {
        let away = Vec2::new(at.x, at.z) - self.middle;
        Vec2::new(away.dot(self.along), away.dot(self.across()))
    }

    /// The other way round: x and z of the world.
    pub fn world(&self, place: Vec2) -> Vec2 {
        self.middle + self.along * place.x + self.across() * place.y
    }

    pub fn across(&self) -> Vec2 {
        Vec2::new(-self.along.y, self.along.x)
    }
}

/// See [`Terrain3D::under`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GroundUnder {
    pub part: GroundPart3D,
    /// The [`TerrainLayer3D`]. `None` where the base shows and has no layer.
    pub layer: Option<ComponentId>,
    /// How much of it there is, up to 1.
    pub weight: f32,
}

/// All that decides about the shares of a ground. As long as it is the same, every place has the same shares.
#[derive(Clone, PartialEq)]
pub(crate) struct GroundStamp {
    frame: GroundFrame,
    size: Vec2,
    there: [bool; 4],
    rules: [GroundRule; 4],
    version: MaskVersion,
}

#[derive(Clone)]
enum MaskVersion {
    /// There is no mask, so the base lies everywhere.
    BaseOnly,
    Unread,
    Painted(u64),
    /// Held, so that no other file ever gets the same address.
    File(Arc<GroundPaint>),
}

impl PartialEq for MaskVersion {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::BaseOnly, Self::BaseOnly) | (Self::Unread, Self::Unread) => true,
            (Self::Painted(a), Self::Painted(b)) => a == b,
            (Self::File(a), Self::File(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// See [`Terrain3D::reader`].
pub(crate) struct GroundReader<'w> {
    mask: Option<&'w GroundPaint>,
    pub stamp: GroundStamp,
}

/// What a game asks a ground while its world is in other hands: everything about it but the mask.
#[derive(Clone)]
pub(crate) struct GroundAsked {
    lies: Lies,
    there: [bool; 4],
    rules: [GroundRule; 4],
    /// The names that the layers have in their document, empty where a layer has none or isn't there.
    names: [String; 4],
    /// What the layers say they are made of.
    made_of: [SurfaceType; 4],
}

#[derive(Clone)]
enum Lies {
    #[cfg(not(target_arch = "wasm32"))]
    Streamed(crate::scene3d::streaming::ground::ActiveGround),
    Mask(AssetPath, GroundStamp),
    /// Its vertices know, and from the world into the space of the mesh.
    Vertices(Arc<CollisionMesh>, Affine3),
}

/// How much of base, red, green and blue the vertices nearest to a place have. `None` for a mesh without colours.
fn shares_of_vertices(mesh: &CollisionMesh, place: Vec3) -> Option<[f32; 4]> {
    let corner = |at: u32| Some((Vec3::from(*mesh.positions.get(at as usize)?), mesh.colors.get(at as usize)?));
    let mut best = (f32::INFINITY, Vec3::ZERO);
    for [a, b, c] in mesh.indices.iter() {
        let [(a, red), (b, green), (c, blue)] = [corner(*a)?, corner(*b)?, corner(*c)?];
        let weights = nearest_in(place, a, b, c);
        let away = (a * weights.x + b * weights.y + c * weights.z).distance_squared(place);
        if away < best.0 {
            let mix = |part: usize| {
                Vec3::new(red[part].into(), green[part].into(), blue[part].into()).dot(weights) / 255.0
            };
            best = (away, Vec3::new(mix(0), mix(1), mix(2)));
        }
    }
    let painted = best.1.max(Vec3::ZERO);
    let sum = painted.element_sum();
    let [r, g, b] = (painted / sum.max(1.0)).to_array();
    best.0.is_finite().then_some([(1.0 - sum).max(0.0), r, g, b])
}

/// How much the normal of an entity's collider points up at a place on it. `None` where no ray from above meets it.
pub(crate) fn up_at(physics: &Physics3D, entity: EntityId, place: Vec3) -> Option<f32> {
    let mut filter = physics3d::Filter::default();
    // Whoever stands there is in the way, and maybe what they carry.
    for _ in 0..3 {
        let hit = physics.raycast(place + Vec3::Y * 0.2, Vec3::NEG_Y, 0.5, filter)?;
        if hit.entity == entity {
            return (hit.normal != Vec3::ZERO).then_some(hit.normal.y);
        }
        filter.exclude = Some(hit.entity);
    }
    None
}

/// The place of a triangle that is nearest to `p`, as the shares of its corners.
fn nearest_in(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, normal) = (b - a, c - a, (b - a).cross(c - a));
    let area = normal.length_squared();
    if area > 0.0 {
        let (v, w) = ((p - a).cross(ac).dot(normal) / area, ab.cross(p - a).dot(normal) / area);
        if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
            return Vec3::new(1.0 - v - w, v, w);
        }
    }
    let on = |from: Vec3, to: Vec3| {
        let way = to - from;
        ((p - from).dot(way) / way.length_squared().max(1e-12)).clamp(0.0, 1.0)
    };
    let (x, y, z) = (on(a, b), on(b, c), on(c, a));
    let sides = [Vec3::new(1.0 - x, x, 0.0), Vec3::new(0.0, 1.0 - y, y), Vec3::new(z, 0.0, 1.0 - z)];
    let away = |s: &Vec3| (a * s.x + b * s.y + c * s.z).distance_squared(p);
    sides.into_iter().min_by(|s, t| away(s).total_cmp(&away(t))).unwrap_or(Vec3::X)
}

/// What is painted with a layer that isn't there counts as base.
fn only_there(mut shares: [f32; 4], there: &[bool; 4]) -> [f32; 4] {
    for at in 1..4 {
        if !there[at] {
            shares[0] += std::mem::take(&mut shares[at]);
        }
    }
    shares
}

impl GroundAsked {
    /// The name of the layer that there is most of at `place` in the world, where it lies and how much of it there is.
    /// `None` until the mask is read.
    pub fn under(&self, masks: &GroundMasks3D, place: Vec3, up: Option<f32>) -> Option<(&str, &'static str, f32)> {
        let (most, share) = self.most(masks, place, up)?;
        Some((&self.names[most], ["base", "red", "green", "blue"][most], share))
    }

    /// What that layer is made of, by itself or by its name.
    #[cfg(feature = "scripting")]
    pub fn made_of(&self, masks: &GroundMasks3D, place: Vec3, up: Option<f32>) -> Option<SurfaceType> {
        let (most, _) = self.most(masks, place, up)?;
        self.made_of[most].known().or_else(|| SurfaceType::of_name(&self.names[most]))
    }

    /// Whether some layer lies on steep ground by itself, so that the answer depends on how steep it is.
    pub fn asks_for_slope(&self) -> bool {
        self.rules.iter().any(GroundRule::asks_for_slope)
    }

    fn most(&self, masks: &GroundMasks3D, place: Vec3, up: Option<f32>) -> Option<(usize, f32)> {
        let shares = match &self.lies {
            #[cfg(not(target_arch = "wasm32"))]
            Lies::Streamed(active) => by_rules(only_there(active.shares(place)?, &self.there), &self.rules, place.y, up),
            Lies::Mask(mask, stamp) => GroundReader { mask: masks.get(mask), stamp: stamp.clone() }.shares(place, up)?,
            Lies::Vertices(mesh, into) => {
                by_rules(only_there(shares_of_vertices(mesh, into.transform_point3(place))?, &self.there), &self.rules, place.y, up)
            }
        };
        let there = (0..4).filter(|&at| at == 0 || self.there[at]);
        let most = there.max_by(|&a, &b| shares[a].total_cmp(&shares[b]))?;
        Some((most, shares[most]))
    }
}

impl GroundReader<'_> {
    /// See [`Terrain3D::shares`]. `up` is the height of the ground's normal there. Without it only what is painted counts.
    pub fn shares(&self, place: Vec3, up: Option<f32>) -> Option<[f32; 4]> {
        let GroundStamp { frame, size, there, rules, version } = &self.stamp;
        let shares = match (self.mask, version) {
            (_, MaskVersion::BaseOnly) => [1.0, 0.0, 0.0, 0.0],
            (mask, _) => {
                let mask = mask?;
                mask.at(frame.place(place) / *size * mask.metres())
            }
        };
        Some(by_rules(only_there(shares, there), rules, place.y, up))
    }
}

impl Terrain3D {
    /// Where the mask lies, for an entity with this place in the world. The renderer and an editor's brush both ask here.
    pub fn frame(&self, entity: &Affine3) -> GroundFrame {
        let (_, turn, at) = entity.to_scale_rotation_translation();
        let along = turn * Vec3::X;
        let along = Vec2::new(along.x, along.z).try_normalize().unwrap_or(Vec2::X);
        let frame = GroundFrame { middle: Vec2::new(at.x, at.z), along };
        GroundFrame { middle: frame.world(self.center), along }
    }

    /// The layers of an entity that are switched on: base, red, green and blue. Of two with the same `paint` the first counts.
    pub fn layers(entity: &Entity) -> [Option<&TerrainLayer3D>; 4] {
        let mut layers = [None; 4];
        for layer in entity.enabled_components::<TerrainLayer3D>() {
            layers[layer.paint as usize].get_or_insert(layer);
        }
        layers
    }

    /// Which layer lies under a foot that stands on an entity with a `Terrain3D`, at `place` in the world. It is the one
    /// that the mask has most of there. `None` without a ground, or until its mask is read.
    pub fn under(world: &World, entity: EntityId, place: Vec3) -> Option<GroundUnder> {
        let shares = Self::shares(world, entity, place)?;
        let layers = Self::layer_ids(world, entity)?;
        let there = (0..4).filter(|at| *at == 0 || layers[*at].is_some());
        let most = there.max_by(|a, b| shares[*a].total_cmp(&shares[*b]))?;
        Some(GroundUnder { part: PARTS[most], layer: layers[most], weight: shares[most] })
    }

    /// How much there is of the base, red, green and blue at `place` in the world, 1 all together, of an entity with a
    /// `Terrain3D`. What is painted with a layer that isn't there counts as base, as it is drawn. `None` in the same cases
    /// as for [`under`](Self::under).
    pub fn shares(world: &World, entity: EntityId, place: Vec3) -> Option<[f32; 4]> {
        let layers = Self::layer_ids(world, entity)?;
        let rules = Self::rules(world, &layers);
        let asks = rules.iter().any(GroundRule::asks_for_slope);
        let up = world.resources.get::<Physics3D>().filter(|_| asks).and_then(|physics| up_at(physics, entity, place));
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(active) = crate::scene3d::streaming::ground::ActiveGround::of(world, entity) {
            return Some(by_rules(only_there(active.shares(place)?, &layers.map(|layer| layer.is_some())), &rules, place.y, up));
        }
        if let Some(reader) = Self::reader(world, entity) {
            return reader.shares(place, up);
        }
        let (mesh, into) = Self::vertices(world, entity)?;
        let there = layers.map(|layer| layer.is_some());
        Some(by_rules(only_there(shares_of_vertices(&mesh, into.transform_point3(place))?, &there), &rules, place.y, up))
    }

    /// Where base, red, green and blue lie by themselves.
    fn rules(world: &World, layers: &[Option<ComponentId>; 4]) -> [GroundRule; 4] {
        let of = |layer| world.component::<TerrainLayer3D>(layer);
        layers.map(|layer| layer.and_then(of).map_or_else(GroundRule::default, TerrainLayer3D::rule))
    }

    /// The same for many places of one ground. `None` without a ground, or if only its vertices know.
    pub(crate) fn reader(world: &World, entity: EntityId) -> Option<GroundReader<'_>> {
        let ground = world.entity(entity)?.enabled_components::<Self>().next()?;
        if ground.vertex_colors {
            return None;
        }
        let masks = world.resources.get::<GroundMasks3D>().filter(|_| !ground.mask.is_empty());
        let mask = masks.and_then(|masks| masks.get(&ground.mask));
        let version = match masks {
            _ if ground.mask.is_empty() => MaskVersion::BaseOnly,
            Some(masks) => masks.version_of(&ground.mask),
            None => MaskVersion::Unread,
        };
        let layers = Self::layer_ids(world, entity)?;
        let stamp = GroundStamp {
            frame: ground.frame(&world.world_matrix(entity)?),
            size: ground.size.abs().max(Vec2::splat(1e-3)),
            there: layers.map(|layer| layer.is_some()),
            rules: Self::rules(world, &layers),
            version,
        };
        Some(GroundReader { mask, stamp })
    }

    /// Where a ground has other shares `now` than `before`, as the lowest and the highest corner of a box in the world, seen from above.
    /// Without an end if nobody knows, and with the corners the wrong way round if it is the same everywhere.
    pub(crate) fn changed(world: &World, entity: EntityId, now: &GroundStamp, before: &GroundStamp) -> [Vec2; 2] {
        const NOWHERE: [Vec2; 2] = [Vec2::INFINITY, Vec2::NEG_INFINITY];
        let part = || {
            let mask = &world.entity(entity)?.enabled_components::<Self>().next()?.mask;
            let lies_there = GroundStamp { version: now.version.clone(), ..before.clone() } == *now;
            world.resources.get::<GroundMasks3D>().filter(|_| lies_there)?.changed(mask, &before.version)
        };
        let Some((size, rect)) = part() else { return [Vec2::NEG_INFINITY, Vec2::INFINITY] };
        if rect.width() == 0 || rect.height() == 0 {
            return NOWHERE;
        }
        // Between the middles of the pixels they are mixed, and past the edge the last ones go on.
        const FAR: f32 = 1e4;
        let low = |from: u32, side: u32| if from == 0 { -FAR } else { (from as f32 - 0.5) / side as f32 - 0.5 };
        let high = |to: u32, side: u32| if to >= side { FAR } else { (to as f32 + 0.5) / side as f32 - 0.5 };
        let (from, to) = (Vec2::new(low(rect.x0, size[0]), low(rect.y0, size[1])), Vec2::new(high(rect.x1, size[0]), high(rect.y1, size[1])));
        let corners = [from, Vec2::new(from.x, to.y), Vec2::new(to.x, from.y), to].map(|corner| now.frame.world(corner * now.size));
        corners.iter().fold(NOWHERE, |[low, high], corner| [low.min(*corner), high.max(*corner)])
    }

    /// The mesh whose vertices say where the layers of a ground lie, with the way from the world into its space. `None` if
    /// they don't, or until the mesh is cooked.
    fn vertices(world: &World, entity: EntityId) -> Option<(Arc<CollisionMesh>, Affine3)> {
        let held = world.entity(entity)?;
        if !held.enabled_components::<Self>().next()?.vertex_colors {
            return None;
        }
        let asset = &held.components::<Mesh3D>().next()?.asset;
        let mesh = world.resources.get::<MeshShapes3D>()?.painted(asset)?;
        Some((mesh.clone(), world.world_matrix(entity)?.inverse()))
    }

    /// See [`GroundAsked`]. `None` without a ground, or if its vertices say where the layers lie and aren't known yet.
    pub(crate) fn asked(world: &World, entity: EntityId) -> Option<GroundAsked> {
        let authored = || match Self::reader(world, entity) {
            Some(reader) => {
                Some(Lies::Mask(world.entity(entity)?.enabled_components::<Self>().next()?.mask.clone(), reader.stamp))
            }
            None => Self::vertices(world, entity).map(|(mesh, into)| Lies::Vertices(mesh, into)),
        };
        #[cfg(not(target_arch = "wasm32"))]
        let lies = crate::scene3d::streaming::ground::ActiveGround::of(world, entity).map(Lies::Streamed).or_else(authored)?;
        #[cfg(target_arch = "wasm32")]
        let lies = authored()?;
        let layers = Self::layer_ids(world, entity)?;
        let names = Self::layer_names(world, entity, &layers)?;
        let made_of = layers.map(|layer| {
            layer.and_then(|layer| world.component::<TerrainLayer3D>(layer)).map_or(SurfaceType::Auto, |layer| layer.surface)
        });
        Some(GroundAsked { lies, there: layers.map(|layer| layer.is_some()), rules: Self::rules(world, &layers), names, made_of })
    }

    /// The names that the layers have in their document, empty where a layer has none or isn't there.
    fn layer_names(world: &World, entity: EntityId, layers: &[Option<ComponentId>; 4]) -> Option<[String; 4]> {
        // The names stand in the order of the components.
        let named = world.get::<ComponentNames>(entity);
        let is_layer = |ty: &str| ty.rsplit('.').next() == Some("TerrainLayer3D");
        let mut written = named.into_iter().flat_map(|names| &names.entries).filter(|(_, ty)| is_layer(ty));
        let mut names: [String; 4] = Default::default();
        for id in world.entity(entity)?.component_ids() {
            if world.component::<TerrainLayer3D>(id).is_none() {
                continue;
            }
            let Some((name, _)) = written.next() else { break };
            if let Some(at) = layers.iter().position(|layer| *layer == Some(id)) {
                names[at].clone_from(name);
            }
        }
        Some(names)
    }

    /// Where the layer with this name lies. `None` if there is no such layer.
    pub(super) fn part_named(world: &World, entity: EntityId, name: &str) -> Option<GroundPart3D> {
        let layers = Self::layer_ids(world, entity)?;
        let names = Self::layer_names(world, entity, &layers)?;
        let at = (0..4).find(|at| layers[*at].is_some() && names[*at] == name)?;
        Some(PARTS[at])
    }

    /// The components of [`layers`](Self::layers).
    fn layer_ids(world: &World, entity: EntityId) -> Option<[Option<ComponentId>; 4]> {
        let mut layers = [None; 4];
        for info in world.entity(entity)?.component_infos().filter(|info| info.enabled) {
            if let Some(layer) = world.component::<TerrainLayer3D>(info.id) {
                layers[layer.paint as usize].get_or_insert(info.id);
            }
        }
        Some(layers)
    }

    /// What is wrong with the layers of an entity that has a `Terrain3D`, for an editor to show. `None` if nothing is.
    pub fn fault(entity: &Entity) -> Option<String> {
        let mut there = [0; 4];
        entity.enabled_components::<TerrainLayer3D>().for_each(|layer| there[layer.paint as usize] += 1);
        const NAMES: [&str; 4] = ["base", "red", "green", "blue"];
        if let Some(at) = there.iter().position(|count| *count > 1) {
            return Some(format!("{} ground layers have the slot {}. Only the first is rendered", there[at], NAMES[at]));
        }
        (there[0] == 0).then(|| "The ground has no layer in the slot base. Unpainted areas are gray".into())
    }
}

/// Pixels of a mask, `x0 <= x < x1` and the same for y.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl PixelRect {
    pub fn width(&self) -> usize {
        (self.x1 - self.x0) as usize
    }
    pub fn height(&self) -> usize {
        (self.y1 - self.y0) as usize
    }
    /// The smallest one with both.
    pub fn union(self, other: Self) -> Self {
        Self {
            x0: self.x0.min(other.x0),
            y0: self.y0.min(other.y0),
            x1: self.x1.max(other.x1),
            y1: self.y1.max(other.y1),
        }
    }
}

/// The mask of a ground while somebody paints it. Red, green and blue of a pixel are never more than 255 together, and
/// what they leave belongs to the base.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundPaint {
    size: [u32; 2],
    metres: Vec2,
    pixels: Vec<[u8; 4]>,
}

/// The largest mask that is read or made, in pixels each way.
pub const LARGEST_MASK: u32 = 8192;

impl GroundPaint {
    /// Base everywhere. `tile_size` is [`Terrain3D::size`].
    pub fn new(pixels: [u32; 2], metres: Vec2) -> Self {
        let size = pixels.map(|side| side.clamp(1, LARGEST_MASK));
        Self { size, metres: metres.max(Vec2::splat(1e-3)), pixels: vec![[0, 0, 0, 255]; (size[0] * size[1]) as usize] }
    }

    /// From red, green, blue and an alpha that doesn't count. `None` if there are more or fewer pixels than `size` says.
    pub fn from_pixels(size: [u32; 2], metres: Vec2, pixels: Vec<[u8; 4]>) -> Option<Self> {
        let whole = size.iter().all(|side| (1..=LARGEST_MASK).contains(side))
            && pixels.len() == size[0] as usize * size[1] as usize;
        whole.then(|| Self {
            size,
            metres: metres.max(Vec2::splat(1e-3)),
            pixels: pixels.into_iter().map(|pixel| tamed([pixel[0], pixel[1], pixel[2]])).collect(),
        })
    }

    pub fn pixels(&self) -> [u32; 2] {
        self.size
    }

    /// All pixels, row by row.
    pub fn data(&self) -> &[[u8; 4]] {
        &self.pixels
    }

    pub fn metres(&self) -> Vec2 {
        self.metres
    }

    /// For a mask that covers more or less ground than before. The picture is stretched with it.
    pub fn set_metres(&mut self, metres: Vec2) {
        self.metres = metres.max(Vec2::splat(1e-3));
    }

    /// Pixels in a metre along x and z.
    fn scale(&self) -> Vec2 {
        Vec2::new(self.size[0] as f32, self.size[1] as f32) / self.metres
    }

    /// Paints a round spot. `middle` and `radius` are metres as [`GroundFrame::place`] gives them. `amount` is how much of
    /// `layer` there shall be, from 0 to 1, and `flow` how much of the way it goes at once in the middle of the spot, at
    /// its edge it goes none. The other layers make room. Returns what has changed.
    pub fn dab(&mut self, middle: Vec2, radius: f32, layer: GroundPart3D, amount: f32, flow: f32) -> Option<PixelRect> {
        let scale = self.scale();
        let (middle, reach) = ((middle / self.metres + 0.5) * scale * self.metres, radius.max(1e-4) * scale);
        let (amount, flow) = (amount.clamp(0.0, 1.0), flow.clamp(0.0, 1.0));
        if !(middle.is_finite() && reach.is_finite()) {
            return None;
        }
        let from = |at: f32| at.floor().max(0.0) as u32;
        let to = |at: f32, side: u32| (at.ceil().max(0.0) as u32).min(side);
        let (low, high) = (middle - reach, middle + reach);
        let mut changed: Option<PixelRect> = None;
        for y in from(low.y)..to(high.y, self.size[1]) {
            for x in from(low.x)..to(high.x, self.size[0]) {
                let away = (Vec2::new(x as f32, y as f32) + 0.5 - middle) / reach;
                let part = (1.0 - away.length_squared()).max(0.0) * flow;
                if part <= 0.0 {
                    continue;
                }
                let pixel = &mut self.pixels[(y * self.size[0] + x) as usize];
                let new = painted(*pixel, layer, amount, part);
                if new != *pixel {
                    *pixel = new;
                    let here = PixelRect { x0: x, y0: y, x1: x + 1, y1: y + 1 };
                    changed = Some(changed.map_or(here, |all| all.union(here)));
                }
            }
        }
        changed
    }

    /// The pixels that are others in `other`. `None` if that is of another size.
    fn difference(&self, other: &Self) -> Option<PixelRect> {
        if self.size != other.size {
            return None;
        }
        let wide = self.size[0] as usize;
        let mut all: Option<PixelRect> = None;
        for (y, (own, new)) in self.pixels.chunks_exact(wide).zip(other.pixels.chunks_exact(wide)).enumerate() {
            if own == new {
                continue;
            }
            let is_other = |at: &usize| own[*at] != new[*at];
            let (first, last) = ((0..wide).find(is_other).unwrap_or(0), (0..wide).rfind(is_other).unwrap_or(0));
            let row = PixelRect { x0: first as u32, y0: y as u32, x1: last as u32 + 1, y1: y as u32 + 1 };
            all = Some(all.map_or(row, |all| all.union(row)));
        }
        Some(all.unwrap_or(PixelRect { x0: 0, y0: 0, x1: 0, y1: 0 }))
    }

    /// Paints what lies under a road, as far as it is in `rect`.
    fn cover(&mut self, all: &[Covered], rect: PixelRect) {
        let wide = self.size[0];
        // They are in the order of the pixels, so the rows outside cost nothing.
        let from = all.partition_point(|one| one.pixel < rect.y0 * wide);
        for one in all[from..].iter().take_while(|one| one.pixel < rect.y1 * wide) {
            if (rect.x0..rect.x1).contains(&(one.pixel % wide)) {
                let pixel = &mut self.pixels[one.pixel as usize];
                *pixel = painted(*pixel, one.layer, 1.0, one.share);
            }
        }
    }

    fn inside(&self, rect: PixelRect) -> PixelRect {
        let (x1, y1) = (rect.x1.min(self.size[0]), rect.y1.min(self.size[1]));
        PixelRect { x0: rect.x0.min(x1), y0: rect.y0.min(y1), x1, y1 }
    }

    /// The pixels of a part, row by row, to put them back later.
    pub fn copy(&self, rect: PixelRect) -> Vec<[u8; 4]> {
        let rect = self.inside(rect);
        let row = |y: u32| (y * self.size[0]) as usize;
        let rows = (rect.y0..rect.y1).map(|y| &self.pixels[row(y) + rect.x0 as usize..row(y) + rect.x1 as usize]);
        rows.flatten().copied().collect()
    }

    /// Puts back what [`copy`](Self::copy) gave for the same part. Does nothing with too few or too many pixels.
    pub fn put(&mut self, rect: PixelRect, pixels: &[[u8; 4]]) {
        let rect = self.inside(rect);
        if rect.width() == 0 || pixels.len() != rect.width() * rect.height() {
            return;
        }
        for (y, from) in (rect.y0..rect.y1).zip(pixels.chunks_exact(rect.width())) {
            let start = (y * self.size[0] + rect.x0) as usize;
            for (to, from) in self.pixels[start..].iter_mut().zip(from) {
                *to = tamed([from[0], from[1], from[2]]);
            }
        }
    }

    /// How much of base, red, green and blue there is at a place in metres from the middle, 1 in all. Between the middles
    /// of the pixels it is mixed, as the renderer does it, and past the edge the last ones go on.
    pub fn at(&self, place: Vec2) -> [f32; 4] {
        let at = (place / self.metres + 0.5) * Vec2::new(self.size[0] as f32, self.size[1] as f32) - 0.5;
        let at = at.clamp(Vec2::ZERO, Vec2::new((self.size[0] - 1) as f32, (self.size[1] - 1) as f32));
        let (low, part) = (at.floor(), at - at.floor());
        let pixel = |x: f32, y: f32| {
            let (x, y) = ((x as u32).min(self.size[0] - 1), (y as u32).min(self.size[1] - 1));
            let [r, g, b, _] = self.pixels[(y * self.size[0] + x) as usize];
            Vec3::new(r.into(), g.into(), b.into()) / 255.0
        };
        let row = |y: f32| pixel(low.x, y).lerp(pixel(low.x + 1.0, y), part.x);
        let [r, g, b] = row(low.y).lerp(row(low.y + 1.0), part.y).to_array();
        [(1.0 - r - g - b).max(0.0), r, g, b]
    }
}

/// The masks of a world's ground in memory, by the path that a [`Terrain3D`] names. An editor puts the one here that
/// somebody paints, and every ground with this path shows it at once.
#[derive(Default)]
pub struct GroundMasks3D {
    masks: HashMap<AssetPath, Painted>,
    /// The files, and `None` for one that isn't there yet. Whoever cooks for this world fills them in.
    files: BTreeMap<AssetPath, Option<Arc<GroundPaint>>>,
    /// Up to where the changes of the world are read.
    looked: SeenChanges,
    /// Goes up with every stroke in any of them.
    version: u64,
    /// The masks that roads are painted over. What somebody has painted by hand stays as it is below them.
    roads: BTreeMap<AssetPath, Below>,
}

/// A mask with roads over it, as it is without them.
#[derive(Default)]
struct Below {
    strips: Vec<Strip>,
    /// What an editor paints. Without it the mask is that of the file.
    hand: Option<GroundPaint>,
    /// The file that is shown with the roads now, or was when the editor let go of its own.
    file: Option<Arc<GroundPaint>>,
    /// What the roads cover of a mask with so many pixels.
    covered: ([u32; 2], Vec<Covered>),
}

impl Below {
    /// The pixels that they cover, as a rectangle.
    fn reach(&self) -> Option<PixelRect> {
        let wide = self.covered.0[0].max(1);
        let each = self.covered.1.iter().map(|one| {
            let (x, y) = (one.pixel % wide, one.pixel / wide);
            PixelRect { x0: x, y0: y, x1: x + 1, y1: y + 1 }
        });
        each.reduce(PixelRect::union)
    }
}

struct Painted {
    paint: GroundPaint,
    version: u64,
    /// All changes after this version are in `changes`.
    complete: u64,
    /// The last changes with the version they made, the oldest first.
    changes: VecDeque<(u64, PixelRect)>,
}

/// Changes that a mask remembers. Who has missed more takes all of it.
const CHANGES: usize = 64;

impl GroundMasks3D {
    /// Shows this mask in place of the file at `path`, which needn't be there yet. `changed` is what is different since
    /// the last call for this path, and with `None` it is all of it.
    pub fn paint(&mut self, path: &AssetPath, paint: &GroundPaint, changed: Option<PixelRect>) {
        if let Some(below) = self.roads.get_mut(path) {
            match below.hand.as_mut().filter(|hand| hand.size == paint.size).zip(changed) {
                Some((hand, changed)) => {
                    let changed = paint.inside(changed);
                    hand.metres = paint.metres;
                    hand.put(changed, &paint.copy(changed));
                }
                None => below.hand = Some(paint.clone()),
            }
        }
        self.show(path, paint, changed);
    }

    /// Shows a mask with the roads over it.
    fn show(&mut self, path: &AssetPath, paint: &GroundPaint, changed: Option<PixelRect>) {
        self.version += 1;
        let covered = self.roads.get_mut(path).map_or(&[][..], |below| {
            if below.covered.0 != paint.size {
                below.covered = (paint.size, Strip::cover(&below.strips, paint.size));
            }
            &below.covered.1[..]
        });
        let known = self.masks.get_mut(path).filter(|mask| mask.paint.size == paint.size);
        let Some((mask, changed)) = known.zip(changed) else {
            let changes = VecDeque::new();
            let mut paint = paint.clone();
            paint.cover(covered, PixelRect { x0: 0, y0: 0, x1: paint.size[0], y1: paint.size[1] });
            let new = Painted { paint, version: self.version, complete: self.version, changes };
            self.masks.insert(path.clone(), new);
            return;
        };
        let changed = paint.inside(changed);
        mask.paint.metres = paint.metres;
        mask.paint.put(changed, &paint.copy(changed));
        mask.paint.cover(covered, changed);
        mask.version = self.version;
        if mask.changes.len() == CHANGES
            && let Some((version, _)) = mask.changes.pop_front()
        {
            mask.complete = version;
        }
        mask.changes.push_back((self.version, changed));
    }

    /// Goes back to the file, once it is ready. Call it after the file is written, and until then the painted one stays.
    pub fn let_go(&mut self, path: &AssetPath) {
        let Some(below) = self.roads.get_mut(path) else {
            self.masks.remove(path);
            return;
        };
        if below.hand.take().is_some() {
            below.file = self.files.get(path).cloned().flatten();
        }
    }

    /// The mask of a path that is painted now, as somebody has painted it, without the roads.
    pub fn painted(&self, path: &AssetPath) -> Option<&GroundPaint> {
        match self.roads.get(path) {
            Some(below) => below.hand.as_ref(),
            None => self.masks.get(path).map(|mask| &mask.paint),
        }
    }

    /// The mask of a path as everybody sees it, painted or from its file and with the roads. `None` until it is read.
    pub fn get(&self, path: &AssetPath) -> Option<&GroundPaint> {
        self.masks.get(path).map(|mask| &mask.paint).or_else(|| self.files.get(path)?.as_deref())
    }

    /// Paints these roads over the masks of their paths, and takes back all others. Returns whether anything is new.
    pub(super) fn lay_roads(&mut self, mut roads: BTreeMap<AssetPath, Vec<Strip>>) -> bool {
        let paths: Vec<AssetPath> = self.roads.keys().chain(roads.keys()).cloned().collect::<BTreeSet<_>>().into_iter().collect();
        let mut is_new = false;
        for path in paths {
            let strips = roads.remove(&path).unwrap_or_default();
            let known = self.roads.get(&path);
            if known.is_some_and(|below| below.strips == strips) {
                continue;
            }
            is_new = true;
            let mut below = self.roads.remove(&path).unwrap_or_else(|| Below {
                hand: self.masks.get(&path).map(|mask| mask.paint.clone()),
                ..Below::default()
            });
            let before = below.reach();
            if below.hand.is_none() && !Self::same(&below.file, &self.files.get(&path).cloned().flatten()) {
                below.file = self.files.get(&path).cloned().flatten();
            }
            below.strips = strips;
            let size = below.hand.as_ref().or(below.file.as_deref()).map_or([0; 2], |paint| paint.size);
            below.covered = (size, Strip::cover(&below.strips, size));
            let changed = before.into_iter().chain(below.reach()).reduce(PixelRect::union);
            let paint = below.hand.clone().map(Arc::new).or_else(|| below.file.clone());
            if below.strips.is_empty() {
                if below.hand.is_none() {
                    self.masks.remove(&path);
                    continue;
                }
            } else {
                self.roads.insert(path.clone(), below);
            }
            if let Some(paint) = paint {
                let is_shown = self.masks.contains_key(&path);
                self.show(&path, &paint, changed.filter(|_| is_shown));
            }
        }
        is_new
    }

    fn same(a: &Option<Arc<GroundPaint>>, b: &Option<Arc<GroundPaint>>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        }
    }

    /// Lays the roads over files that were read since the last call.
    pub(crate) fn follow_files(&mut self) {
        let news: Vec<(AssetPath, Arc<GroundPaint>)> = self.roads.iter().filter(|(_, below)| below.hand.is_none()).filter_map(|(path, below)| {
            let file = self.files.get(path)?.as_ref()?;
            let is_known = below.file.as_ref().is_some_and(|known| Arc::ptr_eq(known, file));
            (!is_known).then(|| (path.clone(), file.clone()))
        }).collect();
        for (path, file) in news {
            if let Some(below) = self.roads.get_mut(&path) {
                below.file = Some(file.clone());
            }
            self.show(&path, &file, None);
        }
    }

    fn version_of(&self, path: &AssetPath) -> MaskVersion {
        match (self.masks.get(path), self.files.get(path)) {
            (Some(mask), _) => MaskVersion::Painted(mask.version),
            (None, Some(Some(file))) => MaskVersion::File(file.clone()),
            _ => MaskVersion::Unread,
        }
    }

    /// The size of the mask of a path, and which of its pixels are others than in the version `before`. `None` if nobody knows.
    fn changed(&self, path: &AssetPath, before: &MaskVersion) -> Option<([u32; 2], PixelRect)> {
        let mask = self.masks.get(path)?;
        let rect = match before {
            // Each number belongs to one mask, so one of another path isn't known here.
            MaskVersion::Painted(seen) if *seen == mask.complete || mask.changes.iter().any(|(version, _)| version == seen) => {
                self.since(path, Some(*seen))?.2
            }
            // The first stroke since the file was read or written.
            MaskVersion::File(file) => file.difference(&mask.paint)?,
            _ => return None,
        };
        Some((mask.paint.size, rect))
    }

    /// Looks through what has changed in the world for masks that are new, and gives the files of all.
    pub(crate) fn wanted(
        &mut self,
        world: &World,
    ) -> impl Iterator<Item = (&AssetPath, &mut Option<Arc<GroundPaint>>)> {
        let files = &mut self.files;
        let mut look = |entity: &Entity| {
            for ground in entity.components::<Terrain3D>().filter(|ground| !ground.mask.is_empty()) {
                if !files.contains_key(&ground.mask) {
                    files.insert(ground.mask.clone(), None);
                }
            }
        };
        match world.changes_since(&mut self.looked) {
            Some(changes) => changes.filter_map(|slot| world.entity_in(slot)).for_each(|(_, entity)| look(entity)),
            None => world.iter().for_each(|(_, entity)| look(entity)),
        }
        self.files.iter_mut()
    }

    /// The painted mask and its version, and what is different in it since `seen`. That is all of it if nobody knows.
    pub(crate) fn since(&self, path: &AssetPath, seen: Option<u64>) -> Option<(&GroundPaint, u64, PixelRect)> {
        let mask = self.masks.get(path)?;
        let [x1, y1] = mask.paint.size;
        let all = PixelRect { x0: 0, y0: 0, x1, y1 };
        let nothing = PixelRect { x0: 0, y0: 0, x1: 0, y1: 0 };
        let seen = seen.filter(|seen| *seen >= mask.complete);
        let changed = seen.map_or(all, |seen| {
            let missed = mask.changes.iter().filter(|(version, _)| *version > seen).map(|(_, rect)| *rect);
            missed.filter(|rect| rect.width() > 0).reduce(PixelRect::union).unwrap_or(nothing)
        });
        Some((&mask.paint, mask.version, changed))
    }
}

impl GroundPaint {
    /// The mask in the bytes of a `.png` or `.jpg`, also one from a paint program.
    pub fn read(bytes: &[u8], metres: Vec2) -> Result<Self, String> {
        let picture = Image::decode(bytes, Filter::Nearest).map_err(|why| why.to_string())?;
        let size = [picture.width(), picture.height()];
        let pixels = picture.rgba().as_chunks::<4>().0.to_vec();
        Self::from_pixels(size, metres, pixels).ok_or_else(|| {
            format!("a mask can have at most {LARGEST_MASK} pixels per side, this one has {} x {}", size[0], size[1])
        })
    }

    /// As a file.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn png(&self) -> Vec<u8> {
        use image::ImageEncoder;
        let rgb: Vec<u8> = self.pixels.iter().flat_map(|[r, g, b, _]| [*r, *g, *b]).collect();
        let mut out = vec![];
        let encoder = image::codecs::png::PngEncoder::new(&mut out);
        // Writing to memory doesn't fail.
        _ = encoder.write_image(&rgb, self.size[0], self.size[1], image::ExtendedColorType::Rgb8);
        out
    }
}

/// Paint programs also write yellow and white. Then each has its share.
fn tamed(color: [u8; 3]) -> [u8; 4] {
    let sum: u32 = color.iter().map(|part| u32::from(*part)).sum();
    let [r, g, b] = color.map(|part| if sum > 255 { (u32::from(part) * 255 / sum) as u8 } else { part });
    [r, g, b, 255]
}

/// A pixel that goes `part` of the way to having `amount` of a layer.
fn painted(old: [u8; 4], layer: GroundPart3D, amount: f32, part: f32) -> [u8; 4] {
    let now = [old[0], old[1], old[2]].map(f32::from);
    let own = (layer as usize).checked_sub(1);
    let wanted = (amount * 255.0).round();
    let others: f32 = (0..3).filter(|at| Some(*at) != own).map(|at| now[at]).sum();
    // The others keep what they have as long as there is room for it.
    let share = if others > 255.0 - wanted { (255.0 - wanted) / others } else { 1.0 };
    let mut new = [0, 0, 0, 255];
    for at in 0..3 {
        let goal = if Some(at) == own { wanted } else { (now[at] * share).floor() };
        let exact = now[at] + (goal - now[at]) * part;
        // A soft brush would otherwise stop before it is there. Rounded this way the three stay below 255 together.
        new[at] = if goal > now[at] { exact.ceil().min(goal) } else { exact.floor().max(goal) } as u8;
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Spatial, Transform3D};

    fn sum(pixel: &[u8; 4]) -> u32 {
        pixel[..3].iter().map(|part| u32::from(*part)).sum()
    }

    #[test]
    fn a_soft_brush_arrives_and_the_others_make_room() {
        let mut paint = GroundPaint::new([64, 32], Vec2::new(16.0, 8.0));
        let middle = Vec2::new(2.0, -1.0);
        assert_eq!(paint.at(middle), [1.0, 0.0, 0.0, 0.0]);
        for layer in [GroundPart3D::Red, GroundPart3D::Blue, GroundPart3D::Green] {
            let rect = paint.dab(middle, 1.5, layer, 1.0, 0.2).unwrap();
            // Four pixels to a metre: 1.5 m around (40, 12).
            assert!(rect.x0 >= 34 && rect.x1 <= 46 && rect.y0 >= 6 && rect.y1 <= 18, "{rect:?}");
            for _ in 0..400 {
                paint.dab(middle, 1.5, layer, 1.0, 0.2);
                assert!(paint.data().iter().all(|pixel| sum(pixel) <= 255));
            }
            let there = paint.at(middle);
            assert_eq!((there[layer as usize], there[0]), (1.0, 0.0), "{layer:?}");
            assert_eq!(paint.dab(middle, 0.5, layer, 1.0, 1.0), None, "nothing is left to paint");
        }
        // Half of one leaves what fits of the others.
        while paint.dab(middle, 1.5, GroundPart3D::Red, 0.5, 0.6).is_some() {}
        let [base, red, green, blue] = paint.at(middle);
        assert!((red - 0.5).abs() < 0.005 && (green - 0.5).abs() < 0.01 && base < 0.01 && blue == 0.0);
        while paint.dab(middle, 3.0, GroundPart3D::Base, 1.0, 0.1).is_some() {}
        assert!(paint.at(middle) == [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(paint.dab(Vec2::new(100.0, 0.0), 1.0, GroundPart3D::Red, 1.0, 1.0), None);
    }

    #[test]
    fn a_stroke_is_taken_back_and_a_file_says_the_same() {
        let mut paint = GroundPaint::new([40, 40], Vec2::splat(4.0));
        paint.dab(Vec2::ZERO, 1.0, GroundPart3D::Green, 0.8, 0.7);
        let (before, all) = (paint.clone(), PixelRect { x0: 0, y0: 0, x1: 40, y1: 40 });
        let copy = paint.copy(all);
        let rect = paint.dab(Vec2::splat(0.4), 1.2, GroundPart3D::Red, 1.0, 1.0).unwrap();
        assert_ne!(paint, before);
        let part: Vec<_> = before.copy(rect);
        paint.put(rect, &part);
        assert_eq!(paint, before, "nothing outside of the rectangle had changed");
        paint.put(all, &copy[1..]);
        assert_eq!(paint, before);
        #[cfg(not(target_arch = "wasm32"))]
        {
            assert_eq!(GroundPaint::read(&paint.png(), paint.metres()).unwrap(), before);
            assert!(GroundPaint::read(b"no picture", Vec2::ONE).is_err());
        }
        let white = GroundPaint::from_pixels([1, 1], Vec2::ONE, vec![[255; 4]]).unwrap();
        assert_eq!(white.data(), [[85, 85, 85, 255]]);
    }

    #[test]
    fn who_looks_later_gets_all_that_was_painted_since() {
        let (path, mut paint) = (AssetPath::new("paint/mask.png"), GroundPaint::new([64, 64], Vec2::splat(64.0)));
        let mut masks = GroundMasks3D::default();
        assert!(masks.since(&path, None).is_none());
        masks.paint(&path, &paint, None);
        let first = masks.since(&path, None).map(|(_, version, all)| (version, all)).unwrap();
        assert_eq!(first.1, PixelRect { x0: 0, y0: 0, x1: 64, y1: 64 });
        let mut rects = vec![];
        for x in [-20.0, 0.0, 20.0] {
            rects.push(paint.dab(Vec2::new(x, 0.0), 2.0, GroundPart3D::Red, 1.0, 1.0).unwrap());
            masks.paint(&path, &paint, rects.last().copied());
        }
        let (shown, version, changed) = masks.since(&path, Some(first.0)).unwrap();
        assert_eq!((shown, changed), (&paint, rects[0].union(rects[2])));
        assert_eq!(masks.since(&path, Some(version)).unwrap().2.width(), 0);
        (0..CHANGES).for_each(|_| masks.paint(&path, &paint, Some(rects[0])));
        assert_eq!(masks.since(&path, Some(version)).unwrap().2, rects[0]);
        assert_eq!(masks.since(&path, Some(first.0)).unwrap().2.width(), 64, "too much was missed");
        // Another size is another picture.
        masks.paint(&path, &GroundPaint::new([32, 32], Vec2::ONE), Some(rects[0]));
        assert_eq!(masks.since(&path, Some(version)).unwrap().2.width(), 32);
        masks.let_go(&path);
        assert!(masks.painted(&path).is_none());
    }

    /// Whoever keeps what lies at each place only has to ask again in the box, for a ground that is turned and moved as well.
    #[test]
    fn a_ground_knows_where_somebody_has_painted_it_since() {
        let path = AssetPath::new("paint/mask.png");
        let mut world = World::new();
        let floor = world.spawn("Floor");
        world.add(floor, Terrain3D { mask: path.clone(), size: Vec2::new(40.0, 20.0), ..Default::default() });
        for paint in [GroundPart3D::Base, GroundPart3D::Red] {
            world.add(floor, TerrainLayer3D { paint, ..Default::default() });
        }
        let turn = glam::Quat::from_rotation_y(0.6);
        let place = crate::scene::Transform3D { position: Vec3::new(3.0, 0.0, -2.0), rotation: turn, ..Default::default() };
        world.set_spatial(floor, crate::scene::Spatial::D3(place));
        let stamp = |world: &World| Terrain3D::reader(world, floor).unwrap().stamp;
        let places = || (-60..60).flat_map(|z| (-60..60).map(move |x| Vec3::new(x as f32 * 0.5, 0.0, z as f32 * 0.5)));
        let shares = |world: &World| -> Vec<_> { places().map(|at| Terrain3D::shares(world, floor, at)).collect() };
        // Whether everything that has changed lies in the box, and which part of all places does.
        let holds = |world: &World, before: &GroundStamp, old: &[Option<[f32; 4]>]| {
            let [low, high] = Terrain3D::changed(world, floor, &stamp(world), before);
            let inside = |at: Vec3| Vec2::new(at.x, at.z).cmpge(low).all() && Vec2::new(at.x, at.z).cmple(high).all();
            let new = shares(world);
            assert!(places().zip(old.iter().zip(&new)).all(|(at, (old, new))| old == new || inside(at)), "{low} {high}");
            places().filter(|at| inside(*at)).count() as f32 / 14_400.0
        };
        let file = GroundPaint::new([256, 128], Vec2::new(40.0, 20.0));
        world.resources.get_or_default::<GroundMasks3D>().files.insert(path.clone(), Some(Arc::new(file.clone())));
        let (before, old) = (stamp(&world), shares(&world));
        let mut paint = file.clone();
        let first = paint.dab(Vec2::new(-12.0, 3.0), 3.0, GroundPart3D::Red, 1.0, 1.0);
        world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, None);
        let part = holds(&world, &before, &old);
        assert!(first.is_some() && part > 0.01 && part < 0.05, "the first stroke on a file, {part}");
        let (before, old) = (stamp(&world), shares(&world));
        for x in [19.0, 17.0] {
            let rect = paint.dab(Vec2::new(x, 0.0), 2.0, GroundPart3D::Red, 1.0, 1.0);
            world.resources.get_or_default::<GroundMasks3D>().paint(&path, &paint, rect);
        }
        let part = holds(&world, &before, &old);
        assert!(part > 0.05 && part < 0.5, "the edge goes on past the mask, {part}");
        world.get_mut::<Terrain3D>(floor).unwrap().size = Vec2::new(30.0, 20.0);
        assert_eq!(holds(&world, &before, &old), 1.0, "it lies elsewhere now");
        let now = stamp(&world);
        let [low, high] = Terrain3D::changed(&world, floor, &now, &now);
        assert!(low.x > high.x);
        world.get_mut::<Terrain3D>(floor).unwrap().mask = AssetPath::new("paint/other.png");
        world.resources.get_or_default::<GroundMasks3D>().paint(&AssetPath::new("paint/other.png"), &paint, None);
        let [low, _] = Terrain3D::changed(&world, floor, &stamp(&world), &now);
        assert_eq!(low, Vec2::NEG_INFINITY, "another mask");
    }

    #[test]
    fn rock_lies_where_the_ground_is_steep_and_what_is_painted_stays() {
        let mut world = World::new();
        let tilted = |world: &mut World, x: f32, degrees: f32| {
            let id = world.spawn("Hill");
            let turn = glam::Quat::from_rotation_z(degrees.to_radians());
            let place = crate::scene::Transform3D { position: Vec3::X * x, rotation: turn, ..Default::default() };
            world.set_spatial(id, crate::scene::Spatial::D3(place));
            world.add(id, crate::components3d::PrototypeBlock3D { size: Vec3::new(10.0, 1.0, 10.0), ..Default::default() });
            world.add(id, Terrain3D { size: Vec2::splat(10.0), ..Default::default() });
            world.add(id, TerrainLayer3D::default());
            world.add(id, TerrainLayer3D { paint: GroundPart3D::Green, slope_min: 35.0, ..Default::default() });
            id
        };
        let hills = [0.0, 25.0, 35.0, 45.0].map(|degrees: f32| (degrees, tilted(&mut world, degrees * 2.0, degrees)));
        crate::components3d::Plants3D::find_ground(&mut world);
        for (degrees, hill) in hills {
            let top = Vec3::new(degrees * 2.0, 0.5 / degrees.to_radians().cos(), 0.0);
            let shares = Terrain3D::shares(&world, hill, top).unwrap();
            let rock = match degrees as u32 {
                0 | 25 => 0.0,
                // The edge is even in the cosine, which `ground.wgsl` has at hand, and that is a little less than half here.
                35 => {
                    let [begins, whole, up] = [30f32, 40.0, 35.0].map(|degrees| degrees.to_radians().cos());
                    let part = (begins - up) / (begins - whole);
                    part * part * (3.0 - 2.0 * part)
                }
                _ => 1.0,
            };
            assert!((shares[2] - rock).abs() < 0.01 && (shares.iter().sum::<f32>() - 1.0).abs() < 1e-5, "{degrees}: {shares:?}");
        }
        assert_eq!(Terrain3D::under(&world, hills[3].1, Vec3::new(90.0, 0.5 / 45f32.to_radians().cos(), 0.0)).unwrap().part, GroundPart3D::Green);
        let green = TerrainLayer3D { paint: GroundPart3D::Green, slope_min: 35.0, ..Default::default() }.rule();
        let all = |shares, up| by_rules(shares, &[GroundRule::default(), GroundRule::default(), green, GroundRule::default()], 0.0, up);
        assert_eq!(all([0.0, 1.0, 0.0, 0.0], Some(0.5)), [0.0, 1.0, 0.0, 0.0], "a path goes over the rock");
        assert_eq!(all([1.0, 0.0, 0.0, 0.0], None), [1.0, 0.0, 0.0, 0.0], "nobody knows how steep it is");
        assert_eq!(TerrainLayer3D { slope_min: 35.0, ..Default::default() }.steep(), [0.0; 2], "the base lies everywhere anyway");
    }

    #[test]
    fn a_layer_lies_between_two_heights() {
        let layer = |altitude_min, altitude_max, slope_min| TerrainLayer3D { paint: GroundPart3D::Red, altitude_min, altitude_max, slope_min, ..Default::default() };
        let red = |layer: TerrainLayer3D, height, up| {
            let mut rules = [GroundRule::default(); 4];
            rules[1] = layer.rule();
            by_rules([1.0, 0.0, 0.0, 0.0], &rules, height, up)[1]
        };
        for (height, much) in [(70.0, 0.0), (80.0, 0.5), (90.0, 1.0), (9_000.0, 1.0)] {
            assert_eq!(red(layer(80.0, 0.0, 0.0), height, None), much, "snow at {height} m");
        }
        for (height, much) in [(-5.0, 0.0), (-1.0, 0.5), (0.5, 1.0), (2.0, 0.5), (3.0, 0.0)] {
            assert_eq!(red(layer(-1.0, 2.0, 0.0), height, Some(1.0)), much, "sand at {height} m");
        }
        assert_eq!(red(layer(0.0, 0.0, 0.0), 0.0, Some(1.0)), 0.0, "only where it is painted");
        let steep = layer(80.0, 0.0, 40.0);
        assert_eq!([(90.0, 0.3), (90.0, 1.0), (10.0, 0.3)].map(|(height, up)| red(steep.clone(), height, Some(up))), [1.0, 0.0, 0.0], "both have to be so");
        assert_eq!(red(steep, 90.0, None), 0.0);
    }

    #[test]
    fn a_foot_finds_the_layer_it_stands_on() {
        let path = AssetPath::new("paint/mask.png");
        let mut world = World::new();
        let floor = world.spawn("Floor");
        world.add(floor, Terrain3D { mask: path.clone(), size: Vec2::splat(10.0), ..Default::default() });
        let layer = |paint| TerrainLayer3D { paint, ..Default::default() };
        let base = world.add(floor, layer(GroundPart3D::Base));
        world.add(floor, layer(GroundPart3D::Red));
        let green = world.add(floor, layer(GroundPart3D::Green));
        world.add(floor, layer(GroundPart3D::Green));
        assert_eq!(Terrain3D::under(&world, floor, Vec3::ZERO), None, "nobody has read the mask");
        // A file knows no metres, so the one that names it counts.
        let mut paint = GroundPaint::new([100, 100], Vec2::ONE);
        paint.dab(Vec2::new(0.3, 0.0), 0.1, GroundPart3D::Green, 1.0, 1.0);
        paint.dab(Vec2::new(-0.3, 0.0), 0.1, GroundPart3D::Blue, 1.0, 1.0);
        let mut masks = GroundMasks3D::default();
        let wanted: Vec<_> =
            masks.wanted(&world).map(|(path, file)| (path.clone(), file.replace(Arc::new(paint.clone())))).collect();
        assert_eq!(wanted, [(path, None)]);
        world.resources.insert(masks);
        let under = |x: f32| Terrain3D::under(&world, floor, Vec3::new(x, 3.0, 0.0)).unwrap();
        assert_eq!((under(3.0).part, under(3.0).layer), (GroundPart3D::Green, green));
        assert_eq!((under(0.0).part, under(0.0).layer, under(0.0).weight), (GroundPart3D::Base, base, 1.0));
        assert_eq!(under(-3.0).part, GroundPart3D::Base, "there is no blue layer");
        assert_eq!(Terrain3D::shares(&world, floor, Vec3::new(-3.0, 0.0, 0.0)), Some([1.0, 0.0, 0.0, 0.0]));
        assert!(Terrain3D::shares(&world, floor, Vec3::new(3.0, 0.0, 0.0)).unwrap()[2] > 0.5);
    }

    #[test]
    fn a_foot_finds_the_layer_in_the_colours_of_the_vertices() {
        let model = AssetPath::new("ground.glb");
        let mut world = World::new();
        let floor = world.spawn("Floor");
        world.set_spatial(floor, Spatial::D3(Transform3D::at(Vec3::X * 100.0)));
        world.add(floor, Mesh3D { asset: model.clone(), ..Default::default() });
        world.add(floor, Terrain3D { vertex_colors: true, ..Default::default() });
        for paint in [GroundPart3D::Base, GroundPart3D::Red, GroundPart3D::Green] {
            world.add(floor, TerrainLayer3D { paint, ..Default::default() });
        }
        assert_eq!(Terrain3D::shares(&world, floor, Vec3::ZERO), None, "it isn't cooked yet");
        assert!(Terrain3D::asked(&world, floor).is_none());
        // Red at the left, nothing in the middle, and at the right half green and half blue.
        let columns = [(-10.0, [255, 0, 0, 255]), (0.0, [0, 0, 0, 255]), (10.0, [0, 128, 127, 255])];
        let mesh = CollisionMesh {
            positions: columns.iter().flat_map(|(x, _)| [[*x, 0.0, -10.0], [*x, 0.0, 10.0]]).collect(),
            colors: columns.iter().flat_map(|(_, color)| [*color; 2]).collect(),
            indices: [[0, 1, 2], [2, 1, 3], [2, 3, 4], [4, 3, 5]].into(),
            ..Default::default()
        };
        crate::components3d::provide_collision(&mut world, &model, &mesh);
        let near = |x: f32, wanted: [f32; 4]| {
            // From above and from beside the ground too.
            for z in [0.0, 5.0, 14.0] {
                let shares = Terrain3D::shares(&world, floor, Vec3::new(100.0 + x, 0.4, z)).unwrap();
                assert!(shares.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.01), "{x} {z}: {shares:?}");
            }
        };
        near(-10.0, [0.0, 1.0, 0.0, 0.0]);
        near(-5.0, [0.5, 0.5, 0.0, 0.0]);
        near(0.0, [1.0, 0.0, 0.0, 0.0]);
        // There is no blue layer.
        near(12.0, [0.5, 0.0, 0.5, 0.0]);
        let asked = Terrain3D::asked(&world, floor).unwrap();
        let (_, paint, share) = asked.under(&GroundMasks3D::default(), Vec3::new(91.0, 0.0, 0.0), None).unwrap();
        assert!(paint == "red" && (share - 0.9).abs() < 0.01, "{paint} {share}");
        // Cooked anew without colours it knows nothing any more.
        crate::components3d::provide_collision(&mut world, &model, &CollisionMesh { colors: [].into(), ..mesh });
        assert_eq!(Terrain3D::shares(&world, floor, Vec3::ZERO), None);
    }

    #[test]
    fn a_mask_turns_with_its_entity_and_keeps_its_metres() {
        let ground = Terrain3D { center: Vec2::new(3.0, 1.0), ..Default::default() };
        let turn = glam::Quat::from_rotation_y(0.7);
        for scale in [Vec3::ONE, Vec3::new(4.0, 0.5, 2.0), Vec3::new(-1.0, 1.0, 1.0)] {
            let entity = Affine3::from_scale_rotation_translation(scale, turn, Vec3::new(10.0, 5.0, -7.0));
            let frame = ground.frame(&entity);
            let at = Vec3::new(10.0, 5.0, -7.0) + turn * Vec3::new(3.0 + 2.0, 9.0, 1.0 - 4.0);
            assert!((frame.place(at) - Vec2::new(2.0, -4.0)).length() < 1e-4, "{scale}");
            assert!((frame.world(Vec2::new(2.0, -4.0)) - Vec2::new(at.x, at.z)).length() < 1e-4);
        }
    }
}

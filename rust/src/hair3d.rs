//! Hair of a figure while somebody changes it: strokes of brushes, with Undo, and what is saved in the `.groom` file.
//!
//! [`HairEdit`] needs no window and no graphics card, so tools of agents use it in the same way as an editor. A scene shows the changed
//! hair when its style is in [`HairStyles3D`](crate::scene3d::HairStyles3D).
//!
//! All places are on the figure at rest, in the space of its model, in meters.

use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

use glam::Vec3;

use crate::components3d::GarmentFile;
use crate::render3d::StrandAt;
use crate::render3d::hair::{Brush, Brushes, DENSE, Groom, GuideMap, HairRegion, HairRing, HairShade, HairStyle, HeadField, LONGEST, Parting, Picked, Shading, Stroke};
use crate::render3d::nanite::mesh3d::import::{FolderFiles, ImportFiles, import};
use crate::render3d::nanite::mesh3d::{RasterClass, TriMesh};

/// So many strokes can be taken back.
const MOST_UNDO: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HairTool {
    /// Turns hair in the direction of the stroke.
    #[default]
    Comb,
    /// Takes bends out of hair.
    Smooth,
    /// Cuts off what hangs beyond the brush.
    Cut,
    /// Lengthens hair along its guide.
    Grow,
    /// Increases the density of hair at the roots under the brush.
    Thicken,
    /// Reduces the density of hair at the roots under the brush.
    ThinOut,
    /// Paints the frizz map on the guides under the brush.
    Frizz,
    /// Paints the wave map on the guides under the brush.
    Wave,
    /// Paints the clump map on the guides under the brush.
    Clump,
}

impl HairTool {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Comb => "Comb",
            Self::Smooth => "Smooth",
            Self::Cut => "Cut",
            Self::Grow => "Grow",
            Self::Thicken => "Thicken",
            Self::ThinOut => "Thin Out",
            Self::Frizz => "Frizz",
            Self::Wave => "Wave",
            Self::Clump => "Clump",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HairHint {
    Skin,
    Clothes,
    Hairline,
}

/// A guide and one visible point that explains a hint.
pub struct HairHintMark {
    pub guide: u32,
    pub place: Vec3,
    pub strand: Option<StrandAt>,
}

pub struct HairRegionPoint {
    pub strand: StrandAt,
    pub place: Vec3,
    pub normal: Vec3,
    pub separate_side: bool,
}

struct EditStep {
    name: String,
    amount: Option<String>,
    stroke: Stroke,
}

enum StrokeName {
    Named(String),
    InRegion(HairTool),
}

/// The hair of one groom file, and what was changed since it was opened.
pub struct HairEdit {
    /// As in the file, without a style.
    groom: Arc<Groom>,
    brushes: Brushes,
    regions: Vec<HairRegion>,
    strand_regions: Vec<HairRegion>,
    representative: Vec<Option<u32>>,
    shading: Arc<Shading>,
    style: Arc<HairStyle>,
    saved: Arc<HairStyle>,
    /// The hair before the stroke that is being made.
    held: Option<(Arc<HairStyle>, StrokeName)>,
    undo: Vec<EditStep>,
    redo: Vec<EditStep>,
    /// The quantization left over from each move of a map brush.
    map_fractions: Vec<f32>,
    /// What a thread calculates, and whether the hair has changed again since it began.
    shades: Option<(Receiver<Option<HairShade>>, bool)>,
}

/// The triangles that hair stays out of: everything without holes, except for the hair cards.
fn solid(mesh: &TriMesh, cards: &str) -> Vec<[Vec3; 3]> {
    let is_solid = |slot: &u8| mesh.slots.get(usize::from(*slot)).is_some_and(|slot| slot.raster == RasterClass::Opaque && slot.name != cards);
    let corners = |triangle: &[u32; 3]| triangle.map(|vertex| mesh.positions[vertex as usize]);
    mesh.indices.iter().zip(&mesh.triangle_slots).filter(|(_, slot)| is_solid(slot)).map(|(triangle, _)| corners(triangle)).collect()
}

impl HairEdit {
    /// Reads the groom and the model it belongs to. Both are paths in the project. That takes about a second, so a window does it on a
    /// thread of its own.
    pub fn open(root: &Path, model: &str, groom: &str) -> Result<Self, String> {
        Self::open_with_source(root, model, groom).map(|(edit, _)| edit)
    }

    /// Also gives the bytes that were read, so a caller can recognize the same version of the file later.
    pub fn open_with_source(root: &Path, model: &str, groom: &str) -> Result<(Self, Vec<u8>), String> {
        let cannot = |path: &str, why: &dyn std::fmt::Display| format!("Can't read {path}: {why}");
        let files = FolderFiles::in_project(root, groom).map_err(|error| cannot(groom, &error))?;
        let source = files.read(groom).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                format!("{groom} doesn't exist")
            } else {
                cannot(groom, &error)
            }
        })?;
        let hair = Groom::read(&source).map_err(|error| cannot(groom, &error))?;
        let files = FolderFiles::in_project(root, model).map_err(|error| cannot(model, &error))?;
        let name = model.rsplit('/').next().unwrap_or(model);
        let name = if files.folder().is_empty() { name.to_owned() } else { format!("{}/{name}", files.folder()) };
        let bytes = files.read(&name).map_err(|error| cannot(model, &error))?;
        let model = import(&name, &bytes, &files).map_err(|error| cannot(model, &error))?;
        let (mesh, _) = crate::assets3d::flatten(&model).map_err(|error| cannot(&name, &error))?;
        let head = solid(&mesh, &hair.slot);
        Ok((Self::new(hair, &head), source))
    }

    /// `head` are triangles whose fronts show outward: the skin, and what the figure wears.
    pub fn new(mut groom: Groom, head: &[[Vec3; 3]]) -> Self {
        let style = groom.style.take().unwrap_or_else(|| Arc::new(HairStyle::new(&groom)));
        let groom = Arc::new(groom);
        let head = Arc::new(HeadField::new(&groom, head));
        let brushes = Brushes::new(groom.clone(), head.clone());
        let shading = Arc::new(Shading::new(groom.clone(), head));
        let strand_regions: Vec<_> = groom.regions().into_iter().map(|(region, _)| region).collect();
        let regions = groom.guide_regions(&strand_regions);
        let mut representative: Vec<Option<u32>> = vec![None; style.marks.len()];
        for (strand, follow) in groom.follows.iter().enumerate() {
            if let Some(pick) = representative.get_mut(usize::from(follow.guides[0]))
                && pick.is_none_or(|old| {
                    let old = &groom.follows[old as usize];
                    follow.to - follow.from > old.to - old.from
                })
            {
                *pick = Some(strand as u32);
            }
        }
        let map_fractions = vec![0.0; style.marks.len()];
        Self { groom, brushes, regions, strand_regions, representative, shading, saved: style.clone(), style, held: None, undo: vec![], redo: vec![], map_fractions, shades: None }
    }

    /// The hair as it is now. It is another `Arc` after each change.
    pub fn style(&self) -> &Arc<HairStyle> {
        &self.style
    }

    /// The style from the last successful read or save.
    pub fn saved_style(&self) -> &Arc<HairStyle> {
        &self.saved
    }

    pub fn groom(&self) -> &Arc<Groom> {
        &self.groom
    }

    /// The hair that a ray meets first.
    pub fn pick(&self, from: Vec3, way: Vec3) -> Option<Picked> {
        self.brushes.pick(&self.style, from, way)
    }

    /// Where a strand that was picked in the image meets its main guide.
    ///
    /// A strand can begin or end partway along its guide. The share here is along the strand in the groom, even after a cut.
    pub fn guide_at_strand(&self, strand: u32, along: f32) -> Option<Picked> {
        self.guide_at_strand_in(&self.style, strand, along)
    }

    fn guide_at_strand_in(&self, style: &HairStyle, strand: u32, along: f32) -> Option<Picked> {
        let own = self.groom.follows.get(strand as usize)?;
        let guide = u32::from(own.guides[0]);
        let points = self.groom.points as usize;
        let first = guide as usize * points;
        let places = style.places.get(first..first + points)?;
        let share = (f32::from(own.from) + (f32::from(own.to) - f32::from(own.from)) * along) / 255.0;
        let step = share * (points - 1) as f32;
        let at = (step as usize).min(points - 2);
        Some(Picked { guide, at: share, place: places[at].lerp(places[at + 1], step - at as f32) })
    }

    /// The root of the guide a drawn strand follows most strongly.
    pub fn strand_root(&self, strand: u32) -> Option<Vec3> {
        self.strand_root_of(strand).map(|(_, root)| root)
    }

    pub fn strand_root_of(&self, strand: u32) -> Option<(u32, Vec3)> {
        let guide = u32::from(self.groom.follows.get(strand as usize)?.guides[0]);
        self.style.places.get(guide as usize * self.groom.points as usize).map(|&root| (guide, root))
    }

    /// The control points of the guide a drawn strand follows most strongly.
    pub fn strand_handles(&self, strand: u32) -> Option<(u32, impl Iterator<Item = (usize, StrandAt, Vec3)> + '_)> {
        let follows = self.groom.follows.get(strand as usize)?;
        let guide = u32::from(follows.guides[0]);
        let points = self.groom.points as usize;
        let first = guide as usize * points;
        let from = f32::from(follows.from) / 255.0;
        let reach = (f32::from(follows.to) / 255.0 - from).max(1.0 / 255.0);
        let last = (self.style.marks[guide as usize].length * (points - 1) as f32).floor() as usize;
        let handles = self.style.places.get(first..first + points)?.iter().copied().enumerate()
            .take(last + 1).skip(1).map(move |(index, place)| {
            let share = index as f32 / (points - 1) as f32;
            (index, StrandAt { number: strand, along: ((share - from) / reach).clamp(0.0, 1.0) }, place)
        });
        Some((guide, handles))
    }

    /// Moves one control and the points inside the brush's reach. The root of each guide stays in place.
    pub fn move_handle(&mut self, brush: &Brush, guide: u32, point: usize, target: Vec3) -> bool {
        self.begin_named_stroke("Move handle");
        let before = &self.held.as_ref().unwrap().0;
        self.brushes.handle(Arc::make_mut(&mut self.style), before, brush, guide, point, target)
    }

    /// The strand nearest a parting control, to move the control with the displayed head.
    pub fn scalp_strand(&self, place: Vec3) -> Option<StrandAt> {
        let count = self.groom.points as usize;
        let nearest = self.representative.iter().enumerate().filter_map(|(guide, &strand)| {
            strand.map(|strand| (self.style.places[guide * count].distance_squared(place), strand))
        }).min_by(|a, b| a.0.total_cmp(&b.0))?;
        Some(StrandAt { number: nearest.1, along: 0.0 })
    }

    /// Adds or moves a parting using the groom from the start of this drag.
    pub fn set_parting(&mut self, index: usize, points: Vec<Vec3>, reach: f32) -> bool {
        self.begin_named_stroke("Parting Line");
        let before = &self.held.as_ref().unwrap().0;
        let points = points.into_iter().map(|point| self.brushes.keep_above_scalp(point)).collect();
        self.brushes.part(Arc::make_mut(&mut self.style), before, index, Parting { points, reach })
    }

    pub fn ring_at_strand(&self, at: StrandAt) -> Option<HairRing> {
        let pick = self.guide_at_strand(at.number, at.along)?;
        let count = self.groom.points as usize;
        let first = pick.guide as usize * count;
        let points = self.style.places.get(first..first + count)?;
        let index = ((pick.at * (count - 1) as f32) as usize).min(count - 2);
        let axis = (points[index + 1] - points[index]).try_normalize()?;
        Some(self.brushes.new_ring(&self.style, pick.place, axis))
    }

    /// A strand to anchor the tie to the visible pose.
    pub fn ring_strand(&self, index: usize) -> Option<StrandAt> {
        let label = u8::try_from(index + 1).ok()?;
        self.style.marks.iter().enumerate().filter(|(_, mark)| mark.ring == label).find_map(|(guide, mark)| {
            let number = self.representative[guide]?;
            let follow = &self.groom.follows[number as usize];
            let share = (f32::from(mark.ring_at) - f32::from(follow.from)) / f32::from((follow.to - follow.from).max(1));
            Some(StrandAt { number, along: share.max(0.0) })
        })
    }

    pub fn set_ring(&mut self, index: usize, ring: HairRing) -> bool {
        self.begin_named_stroke("Hair Tie");
        let before = &self.held.as_ref().unwrap().0;
        self.brushes.tie(Arc::make_mut(&mut self.style), before, index, ring)
    }

    /// The region of a strand picked from the rendered hair.
    pub fn strand_region(&self, strand: u32) -> Option<HairRegion> {
        self.strand_regions.get(strand as usize).copied()
    }

    /// Samples along the visible lengths of the guides of a selected region.
    pub fn region_points(&self, region: Option<HairRegion>) -> Vec<HairRegionPoint> {
        self.region_points_in(&self.style, region)
    }

    /// Region samples for the style the preview is showing, including a saved comparison.
    pub fn region_points_in(&self, style: &HairStyle, region: Option<HairRegion>) -> Vec<HairRegionPoint> {
        if !style.fits(&self.groom) {
            return Vec::new();
        }
        let strands = self.strand_regions.iter().enumerate().filter(|(_, which)| region.is_none_or(|region| **which == region));
        let step = strands.clone().count().div_ceil(96).max(1);
        strands.step_by(step).flat_map(|(strand, _)| {
            let strand = strand as u32;
            let root = self.groom.place(strand as usize * self.groom.points as usize);
            let fallback = (root - (self.groom.high + self.groom.low) * 0.5).normalize_or(Vec3::Y);
            let normal = self.brushes.scalp_normal(root).normalize_or(fallback);
            let guide = usize::from(self.groom.follows[strand as usize].guides[0]);
            let length = style.marks[guide].length;
            let separate_side = matches!(region, Some(HairRegion::Fringe | HairRegion::Sides)) && root.x < 0.0;
            (0..=10).filter_map(move |step| {
                let share = step as f32 / 10.0;
                let along = share * length;
                let place = self.guide_at_strand_in(style, strand, along)?.place;
                Some(HairRegionPoint { strand: StrandAt { number: strand, along }, place, normal, separate_side })
            })
        }).collect()
    }

    pub fn shows_region_sample(&self, place: Vec3, towards: Vec3) -> bool {
        !self.shading.head().hides(place, towards)
    }

    /// Builds a collision field from the fitted models worn in the preview, in figure rest space.
    /// Callers load this beside the editor because the models may be large.
    pub fn clothing_field(root: &Path, groom: &Groom, worn: &[GarmentFile]) -> Result<HeadField, String> {
        let mut triangles = Vec::new();
        for garment in worn {
            let name = garment.model.file();
            let read = || -> Result<TriMesh, String> {
                let files = FolderFiles::in_project(root, name).map_err(|error| error.to_string())?;
                let bytes = files.read(name).map_err(|error| error.to_string())?;
                let model = import(name, &bytes, &files).map_err(|error| error.to_string())?;
                crate::assets3d::flatten(&model).map(|(mesh, _)| mesh)
            };
            let mesh = read().map_err(|error| format!("Can't check hair against {name}: {error}"))?;
            triangles.extend(solid(&mesh, &groom.slot));
        }
        Ok(HeadField::new(groom, &triangles))
    }

    /// A point on each guide involved in the diagnosed issue.
    pub fn hints(&self, hint: HairHint, clothes: Option<&HeadField>) -> Vec<HairHintMark> {
        let contacts = match hint {
            HairHint::Skin => self.brushes.contacts(&self.style, None),
            HairHint::Clothes => clothes.map_or_else(Vec::new, |field| self.brushes.contacts(&self.style, Some(field))),
            HairHint::Hairline => self.regions.iter().zip(&self.style.marks).enumerate().filter(|(_, (region, mark))| {
                **region == HairRegion::Fringe && mark.density < DENSE / 2
            }).map(|(guide, _)| {
                (guide as u32, 0.0, self.style.places[guide * self.groom.points as usize])
            }).collect(),
        };
        contacts.into_iter().map(|(guide, at, place)| {
            let strand = self.representative[guide as usize].map(|number| {
                let follow = &self.groom.follows[number as usize];
                let along = (at * 255.0 - f32::from(follow.from)) / f32::from((follow.to - follow.from).max(1));
                StrandAt { number, along: along.max(0.0) }
            });
            HairHintMark { guide, place, strand }
        }).collect()
    }

    /// Repairs the selected issue in one undoable operation and returns whether any guide could be improved.
    pub fn fix_hint(&mut self, hint: HairHint, clothes: Option<&HeadField>) -> bool {
        if hint == HairHint::Clothes && clothes.is_none() {
            return false;
        }
        self.begin_named_stroke(match hint {
            HairHint::Skin => "Clear hair from skin",
            HairHint::Clothes => "Clear hair from clothes",
            HairHint::Hairline => "Fill the hairline",
        });
        let style = Arc::make_mut(&mut self.style);
        let changed = match hint {
            HairHint::Skin => self.brushes.clear_contacts(style, None),
            HairHint::Clothes => self.brushes.clear_contacts(style, clothes),
            HairHint::Hairline => {
                let mut changed = false;
                for (region, mark) in self.regions.iter().zip(&mut style.marks) {
                    if *region == HairRegion::Fringe && mark.density < DENSE / 2 {
                        mark.density = DENSE;
                        changed = true;
                    }
                }
                changed
            }
        };
        self.end_stroke();
        changed
    }

    /// Mean length and density of the guides in a region, as multiples of the original file.
    pub fn region_amounts(&self, region: HairRegion) -> Option<(f32, f32)> {
        self.region_amounts_at(region, &self.style)
    }

    fn region_amounts_at(&self, region: HairRegion, style: &HairStyle) -> Option<(f32, f32)> {
        let (sum, density, count) = self.regions.iter().zip(&style.marks)
            .filter(|(which, _)| **which == region)
            .fold((0.0, 0.0, 0), |(sum, density, count), (_, mark)| {
                (sum + mark.length, density + f32::from(mark.density), count + 1)
            });
        (count > 0).then(|| (sum / count as f32, density / (count as f32 * f32::from(DENSE))))
    }

    pub fn region_map(&self, region: HairRegion, map: GuideMap) -> Option<f32> {
        self.region_map_at(region, map, &self.style)
    }

    fn region_map_at(&self, region: HairRegion, map: GuideMap, style: &HairStyle) -> Option<f32> {
        let (sum, count) = self.regions.iter().zip(&style.marks).filter(|(own, _)| **own == region)
            .fold((0.0, 0), |(sum, count), (_, &mark)| (sum + f32::from(map.amount(mark)), count + 1));
        (count > 0).then(|| sum / (count as f32 * 255.0))
    }

    /// Adjusts the guides together from the start of the stroke, retaining differences between them.
    pub fn set_region_map(&mut self, region: HairRegion, map: GuideMap, value: f32) -> bool {
        if !value.is_finite() { return false }
        let start = self.held.as_ref().map_or(&self.style, |(style, _)| style).clone();
        let Some(before) = self.region_map_at(region, map, &start) else { return false };
        let change = (value.clamp(0.0, 1.0) - before) * 255.0;
        self.begin_named_stroke("Edit region");
        let style = Arc::make_mut(&mut self.style);
        let mut changed = false;
        for (&own, (&before, mark)) in self.regions.iter().zip(start.marks.iter().zip(&mut style.marks)) {
            if own == region {
                let at = map.value(mark);
                let next = (f32::from(map.amount(before)) + change).round().clamp(0.0, 255.0) as u8;
                changed |= *at != next;
                *at = next;
            }
        }
        changed
    }

    /// Changes the region's guide lengths or densities together. Call `end_stroke` to make the adjustment one step of Undo.
    pub fn set_region(&mut self, region: HairRegion, length: Option<f32>, density: Option<f32>) -> bool {
        let start = self.held.as_ref().map_or(&self.style, |(style, _)| style).clone();
        let Some((old_length, old_density)) = self.region_amounts_at(region, &start) else { return false };
        let length = length.filter(|value| value.is_finite()).map(|value| value.clamp(0.0, LONGEST));
        let density = density.filter(|value| value.is_finite()).map(|value| value.clamp(0.0, f32::from(u8::MAX) / f32::from(DENSE)));
        if length.is_none() && density.is_none() {
            return false;
        }
        self.begin_named_stroke("Edit region");
        let mut changed = false;
        let style = Arc::make_mut(&mut self.style);
        let guides = self.regions.iter().zip(start.marks.iter().zip(&mut style.marks));
        for (_, (before, mark)) in guides.filter(|(which, _)| **which == region) {
            if let Some(length) = length {
                let next = if old_length > 0.0 { (before.length * (length / old_length)).min(LONGEST) } else { length };
                changed |= next != mark.length;
                mark.length = next;
            }
            if let Some(density) = density {
                let next = if old_density > 0.0 { f32::from(before.density) * (density / old_density) } else { density * f32::from(DENSE) };
                let next = next.round().clamp(0.0, f32::from(u8::MAX)) as u8;
                changed |= next != mark.density;
                mark.density = next;
            }
        }
        changed
    }

    /// Names the stroke when it begins. Its name and the changes are kept together in Undo.
    pub fn begin_named_stroke(&mut self, name: impl Into<String>) {
        self.held.get_or_insert_with(|| (self.style.clone(), StrokeName::Named(name.into())));
    }

    /// Adds the region with the most changed strands to the brush's history entry when it ends.
    pub fn begin_region_stroke(&mut self, tool: HairTool) {
        self.held.get_or_insert_with(|| (self.style.clone(), StrokeName::InRegion(tool)));
    }

    /// Moves a brush from one place to another. All moves until [`end_stroke`](Self::end_stroke) are one step of Undo. Says whether
    /// anything has changed.
    pub fn stroke(&mut self, tool: HairTool, brush: &Brush, from: Vec3, to: Vec3) -> bool {
        self.stroke_with_reverse(tool, brush, from, to, false)
    }

    pub fn stroke_with_reverse(&mut self, tool: HairTool, brush: &Brush, from: Vec3, to: Vec3, reverse: bool) -> bool {
        self.stroke_in(tool, brush, from, to, reverse, None)
    }

    /// Cut from the viewport, through the guides along the view direction.
    pub fn cut_through(&mut self, brush: &Brush, from: Vec3, to: Vec3, ahead: Vec3) -> bool {
        self.stroke_in(HairTool::Cut, brush, from, to, false, Some(ahead))
    }

    fn stroke_in(&mut self, tool: HairTool, brush: &Brush, from: Vec3, to: Vec3, reverse: bool, ahead: Option<Vec3>) -> bool {
        let held = self.held.get_or_insert_with(|| (self.style.clone(), StrokeName::Named(tool.name().into()))).0.clone();
        // The first move copies the hair, which `held` and the scene still have.
        let style = Arc::make_mut(&mut self.style);
        let is_changed = match tool {
            HairTool::Comb => self.brushes.comb_from(style, Some(&held), brush, from, to),
            HairTool::Smooth => self.brushes.smooth_from(style, Some(&held), brush, from, to),
            HairTool::Cut => match ahead {
                Some(ahead) => self.brushes.cut_through(style, brush, from, to, ahead),
                None => self.brushes.cut(style, brush, from, to),
            },
            HairTool::Grow => self.brushes.resize(style, brush, from, to, !reverse),
            HairTool::Thicken => self.brushes.paint_map(style, brush, [from, to], GuideMap::Density, !reverse, &mut self.map_fractions),
            HairTool::ThinOut => self.brushes.paint_map(style, brush, [from, to], GuideMap::Density, reverse, &mut self.map_fractions),
            HairTool::Frizz => self.brushes.paint_map(style, brush, [from, to], GuideMap::Frizz, !reverse, &mut self.map_fractions),
            HairTool::Wave => self.brushes.paint_map(style, brush, [from, to], GuideMap::Wave, !reverse, &mut self.map_fractions),
            HairTool::Clump => self.brushes.paint_map(style, brush, [from, to], GuideMap::Clump, !reverse, &mut self.map_fractions),
        };
        if !is_changed && *self.style == *held {
            self.style = held;
        }
        is_changed
    }

    /// Ends the stroke. The normals of the changed hair and the light that arrives there follow with [`poll`](Self::poll).
    pub fn end_stroke(&mut self) {
        let Some((before, name)) = self.held.take() else { return };
        self.map_fractions.fill(0.0);
        let Some(stroke) = Stroke::new(&before, &self.style) else { return };
        let name = match name {
            StrokeName::Named(name) => name,
            StrokeName::InRegion(tool) => self.stroke_region(&stroke)
                .map_or_else(|| tool.name().to_owned(), |region| format!("{} {}", tool.name(), region.name())),
        };
        let amount = self.stroke_amount(&stroke, &before);
        if self.undo.len() >= MOST_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(EditStep { name, amount, stroke });
        self.redo.clear();
        self.shade();
    }

    fn stroke_region(&self, stroke: &Stroke) -> Option<HairRegion> {
        let mut changed = vec![false; self.regions.len()];
        for guide in stroke.changed_guides() {
            changed[guide] = true;
        }
        let mut by_region = [0; HairRegion::ALL.len()];
        for (follow, region) in self.groom.follows.iter().zip(&self.strand_regions) {
            let [second, third] = follow.shares.map(u32::from);
            let shares = [255u32.saturating_sub(second + third), second, third];
            if follow.guides.into_iter().zip(shares).any(|(guide, share)| share != 0 && changed[usize::from(guide)]) {
                by_region[*region as usize] += 1;
            }
        }
        let most = by_region.iter().copied().max().filter(|&count| count > 0)?;
        let mut regions = HairRegion::ALL.into_iter().filter(|region| by_region[*region as usize] == most);
        let first = regions.next()?;
        regions.next().is_none().then_some(first)
    }

    fn stroke_amount(&self, stroke: &Stroke, before: &HairStyle) -> Option<String> {
        let points = self.groom.points as usize;
        let length = |style: &HairStyle, guide: usize| {
            let end = style.marks[guide].length * (points - 1) as f32;
            let places = &style.places[guide * points..][..points];
            places.windows(2).enumerate().map(|(at, ends)| {
                let share = if at + 2 == points { (end - at as f32).max(0.0) } else { (end - at as f32).clamp(0.0, 1.0) };
                share * ends[0].distance(ends[1])
            }).sum::<f32>()
        };
        let (mut delta, mut lengths, mut old_density, mut new_density, mut densities) = (0.0, 0, 0_u32, 0_u32, 0_u32);
        for guide in stroke.changed_guides() {
            let (old, new) = (before.marks[guide], self.style.marks[guide]);
            if old.length != new.length {
                delta += length(&self.style, guide) - length(before, guide);
                lengths += 1;
            }
            if old.density != new.density {
                old_density += u32::from(old.density);
                new_density += u32::from(new.density);
                densities += 1;
            }
        }
        if lengths > 0 {
            let signed = delta * 100.0 / lengths as f32;
            let sign = if signed < 0.0 { "−" } else { "+" };
            return Some(format!("{sign}{:.1} cm", signed.abs()));
        }
        (densities > 0).then(|| {
            let reference = if old_density == 0 { u32::from(DENSE) * densities } else { old_density };
            format!("{:.1}×", new_density as f32 / reference as f32)
        })
    }

    /// Takes back the stroke that is being made, as Escape does.
    pub fn cancel_stroke(&mut self) {
        if let Some((before, _)) = self.held.take() {
            self.map_fractions.fill(0.0);
            self.style = before;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The names in chronological order. Step zero is the state before the first entry.
    pub fn history_names(&self) -> impl Iterator<Item = &str> {
        self.history_entries().map(|(name, _)| name)
    }

    pub fn history_entries(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.undo.iter().chain(self.redo.iter().rev()).map(|step| (step.name.as_str(), step.amount.as_deref()))
    }

    pub fn history_position(&self) -> usize {
        self.undo.len()
    }

    pub fn go_to_history(&mut self, step: usize) -> bool {
        self.end_stroke();
        let step = step.min(self.undo.len() + self.redo.len());
        let before = self.history_position();
        for _ in 0..before.abs_diff(step) {
            self.turn_step(step > before);
        }
        if step != before {
            self.shade();
        }
        step != before
    }

    pub fn undo(&mut self) -> bool {
        self.end_stroke();
        self.go_to_history(self.undo.len().saturating_sub(1))
    }

    pub fn redo(&mut self) -> bool {
        self.end_stroke();
        self.go_to_history(self.undo.len() + 1)
    }

    fn turn_step(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        if let Some(mut step) = from.pop() {
            step.stroke.swap(Arc::make_mut(&mut self.style));
            to.push(step);
        }
    }

    /// Whether the file has other hair than this.
    pub fn is_changed(&self) -> bool {
        // The shade follows from the rest.
        let (now, then) = (&*self.style, &*self.saved);
        !Arc::ptr_eq(&self.style, &self.saved) && (now.places != then.places || now.marks != then.marks || now.partings != then.partings || now.rings != then.rings)
    }

    /// Whether the normals and the light of the last change are still to come.
    pub fn is_shading(&self) -> bool {
        self.shades.is_some()
    }

    fn shade(&mut self) {
        if let Some((_, is_old)) = &mut self.shades {
            *is_old = true;
            return;
        }
        let (send, receive) = sync_channel(1);
        let (shading, style) = (self.shading.clone(), self.style.clone());
        let work = move || drop(send.send(shading.shade(&style)));
        // Without a thread the hair keeps its last shade, and the next change tries again.
        if std::thread::Builder::new().name("hair shade".into()).spawn(work).is_ok() {
            self.shades = Some((receive, false));
        }
    }

    /// Takes over what the thread has calculated. Says whether the hair looks different now. A tool asks in each frame while
    /// [`is_shading`](Self::is_shading).
    pub fn poll(&mut self) -> bool {
        let Some((receive, is_old)) = &self.shades else { return false };
        let (shade, is_old) = match receive.try_recv() {
            Ok(shade) => (shade, *is_old),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => (None, *is_old),
        };
        self.shades = None;
        if is_old {
            self.shade();
            return false;
        }
        let Some(shade) = shade.map(Arc::new) else { return false };
        // A stroke that began in between is taken back to this one.
        for style in self.held.iter_mut().map(|(style, _)| style).chain([&mut self.style]) {
            Arc::make_mut(style).shade = Some(shade.clone());
        }
        true
    }

    /// The file with the hair as it is now. It has the hair as it was made as well, so that this can always be brought back. Waits for the
    /// shade, and takes a few tenths of a second.
    pub fn file(&mut self) -> Vec<u8> {
        self.end_stroke();
        while let Some((receive, is_old)) = self.shades.take() {
            let shade = receive.recv().ok().flatten();
            if is_old {
                self.shade();
            } else if let Some(shade) = shade {
                Arc::make_mut(&mut self.style).shade = Some(Arc::new(shade));
            }
        }
        Groom { style: Some(self.style.clone()), ..(*self.groom).clone() }.write()
    }

    /// Says that [`file`](Self::file) is on the disk.
    pub fn was_saved(&mut self) {
        self.saved = self.style.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render3d::hair::Follows;

    /// 100 strands of 10 cm that hang beside each other above a square floor, which stands for a head.
    fn edit() -> HairEdit {
        let mut groom = Groom {
            points: 8,
            low: Vec3::new(-0.1, 0.0, -0.1),
            high: Vec3::new(0.1, 0.2, 0.1),
            slot: "hair".into(),
            bones: vec!["Head".into()],
            pairs: vec![[0, 0]],
            ..Default::default()
        };
        for strand in 0..100u16 {
            for point in 0..8u16 {
                groom.places.push([20_000 + strand % 10 * 2000, 16_384 + point * 4681, 20_000 + strand / 10 * 2000]);
                groom.normals.push([128, 128]);
                groom.openness.push(128);
                groom.widths.push(255);
                groom.weights.push(0);
            }
            groom.follows.push(Follows { guides: [strand; 3], to: 255, ..Follows::default() });
        }
        groom.guide_places = groom.places.clone();
        let [a, b, c, d] = [[-0.1, -0.1], [-0.1, 0.1], [0.1, 0.1], [0.1, -0.1]].map(|[x, z]| Vec3::new(x, 0.05, z));
        HairEdit::new(groom, &[[a, b, c], [a, c, d]])
    }

    #[test]
    fn a_new_tie_starts_narrower_than_the_bundle_and_hair_widens_below_it() {
        let mut edit = edit();
        let ring = edit.ring_at_strand(StrandAt { number: 44, along: 0.52 }).unwrap();
        let before = edit.style().clone();
        assert!(edit.set_ring(0, ring));
        let after = edit.style();
        let count = edit.groom.points as usize;
        let radial = |point: Vec3| {
            let offset = point - ring.middle;
            (offset - ring.axis * offset.dot(ring.axis)).length()
        };
        let tightened: Vec<_> = before.places.chunks_exact(count).zip(after.places.chunks_exact(count))
            .zip(&after.marks).filter(|((old, new), mark)| mark.ring == 1 && old != new).collect();
        assert!(!tightened.is_empty(), "a new tie left every guide untouched");
        assert!(tightened.iter().any(|((old, new), mark)| {
            let at = f32::from(mark.ring_at) / 255.0 * (count - 1) as f32;
            let segment = (at as usize).min(count - 2);
            let tied = new[segment].lerp(new[segment + 1], at - segment as f32);
            radial(tied) <= ring.radius + 0.0005
                && radial(old[count - 1]) > ring.radius
                && radial(new[count - 1]) > radial(tied) + 0.001
        }), "the hair does not spread below the tie");
    }

    #[test]
    fn tightening_a_hair_tie_keeps_every_bound_guide_and_undoes_together() {
        let mut edit = edit();
        let before = edit.style().clone();
        let mut ring = HairRing { middle: Vec3::new(0.01, 0.115, 0.01), axis: Vec3::Y, radius: 0.035 };
        assert!(edit.set_ring(0, ring));
        let bound = |style: &HairStyle| style.marks.iter().enumerate().filter(|(_, mark)| mark.ring == 1)
            .map(|(guide, _)| guide).collect::<Vec<_>>();
        let gathered = bound(edit.style());
        assert!(gathered.len() > 1);
        ring.radius = 0.028;
        assert!(edit.set_ring(0, ring));
        assert!(gathered.iter().all(|guide| edit.style().marks[*guide].ring == 1));
        for guide in bound(edit.style()) {
            let points = &edit.style().places[guide * 8..(guide + 1) * 8];
            let within = points.windows(2).any(|pair| {
                let share = (ring.middle.y - pair[0].y) / (pair[1].y - pair[0].y);
                (0.0..=1.0).contains(&share) && pair[0].lerp(pair[1], share).distance(ring.middle) <= ring.radius + 0.00001
            });
            assert!(within, "guide {guide} misses the ring");
        }
        edit.end_stroke();
        assert!(edit.undo() && !edit.can_undo() && edit.style().rings.is_empty());
        assert_eq!(edit.style().marks, before.marks);
        assert_eq!(edit.style().places, before.places);
        assert!(edit.redo() && edit.style().rings == [ring]);
    }

    #[test]
    fn parting_sends_guides_to_both_sides_and_is_one_undo() {
        let mut edit = edit();
        let style = Arc::make_mut(&mut edit.style);
        for guide in style.places.chunks_exact_mut(8) {
            for (index, point) in guide.iter_mut().enumerate() {
                point.z += index as f32 * 0.008;
            }
        }
        let before = edit.style().clone();
        let reach = 0.025;
        let points = (-2..=2).map(|step| Vec3::new(-0.002, 0.05, step as f32 * 0.022)).collect::<Vec<_>>();
        assert!(edit.set_parting(0, points.clone(), reach));
        assert!(edit.set_parting(0, points.iter().map(|at| *at + Vec3::Z * 0.002).collect(), reach));
        edit.end_stroke();
        let part = edit.style();
        assert_eq!(part.partings[0].points.len(), 5);
        assert!(part.marks.iter().any(|mark| mark.side == -1));
        assert!(part.marks.iter().any(|mark| mark.side == 1));
        assert_ne!(part.places, before.places);
        let root = |p: &HairStyle| p.places.iter().step_by(8).copied().collect::<Vec<_>>();
        assert_eq!(root(part), root(&before));
        let mut unchanged = 0;
        let mut away = [false; 2];
        for (from, to) in before.places.chunks_exact(8).zip(part.places.chunks_exact(8)) {
            let middle = (edit.groom.high + edit.groom.low) * 0.5;
            let normal = edit.brushes.scalp_normal(from[0]).normalize_or((from[0] - middle).normalize_or(Vec3::Y));
            for (before, after) in from.windows(2).zip(to.windows(2)) {
                let before = before[1] - before[0];
                let after = after[1] - after[0];
                assert!((before.length() - after.length()).abs() < 0.00001);
                assert!((before - after).dot(normal).abs() < 0.00001);
            }
            let across = from[0].x + 0.002;
            if across.abs() >= reach {
                assert_eq!(from, to);
                unchanged += 1;
            } else if (to[1].x - to[0].x).signum() == across.signum() && (to[1].x - from[1].x).abs() > 0.0001 {
                away[usize::from(across > 0.0)] = true;
            }
        }
        assert!(unchanged > 0 && away == [true; 2]);
        let mean_height = |style: &HairStyle| style.places.iter().map(|point| point.y - 0.05).sum::<f32>() / style.places.len() as f32;
        assert!(mean_height(part) <= mean_height(&before) + 0.003);
        assert!(edit.undo() && !edit.can_undo());
        assert!(edit.style().partings.is_empty());
        assert_eq!(edit.style().places, before.places);
        assert!(edit.redo() && edit.style().partings.len() == 1);
    }

    #[test]
    fn a_contact_hint_repairs_only_the_intersecting_guide_and_undoes_it() {
        let plain = edit();
        let head = crate::render3d::nanite::mesh3d::primitives::cuboid(Vec3::new(0.2, 0.08, 0.2));
        let faces: Vec<_> = head.indices.iter().map(|face| face.map(|at| head.positions[at as usize] + Vec3::Y * 0.01)).collect();
        let mut edit = HairEdit::new((*plain.groom).clone(), &faces);
        assert!(edit.hints(HairHint::Skin, None).is_empty());
        let count = edit.groom.points as usize;
        let style = Arc::make_mut(&mut edit.style);
        style.places[count - 1].y = 0.043;
        let before = edit.style.clone();
        let hints = edit.hints(HairHint::Skin, None);
        assert_eq!(hints.iter().map(|mark| mark.guide).collect::<Vec<_>>(), [0]);
        assert!(edit.fix_hint(HairHint::Skin, None));
        assert!(edit.hints(HairHint::Skin, None).is_empty());
        assert_eq!(edit.style.places[0], before.places[0]);
        assert_eq!(edit.style.places[count..], before.places[count..]);
        assert!(edit.undo());
        assert_eq!(edit.style.places, before.places);
    }

    #[test]
    fn a_viewport_cut_crosses_every_depth_of_the_bundle() {
        let mut edit = edit();
        let blade = 0.106;
        let brush = Brush { is_mirrored: false, radius: 0.008, uneven_ends: 0.2, ..Brush::default() };
        let from = Vec3::new(-0.045, blade, -0.039);
        let to = Vec3::new(0.02, blade, -0.039);
        for at in 0u32..10 {
            let end = from.lerp(to, at as f32 / 9.0);
            let start = from.lerp(to, at.saturating_sub(1) as f32 / 9.0);
            edit.cut_through(&brush, start, end, Vec3::Z);
        }
        let length = edit.groom.points as usize;
        let mut cut = 0;
        for (points, mark) in edit.style.places.chunks_exact(length).zip(&edit.style.marks) {
            let x = points[0].x;
            if x >= from.x && x <= to.x {
                let at = mark.length * (length - 1) as f32;
                let segment = (at as usize).min(length - 2);
                let tip = points[segment].lerp(points[segment + 1], at - segment as f32);
                assert!(tip.y <= blade + 0.0024 && tip.y > blade - 0.01, "{tip:?}");
                assert_eq!(mark.uneven_ends, 51);
                cut += 1;
            } else if x > to.x + brush.radius || x < from.x - brush.radius {
                assert_eq!(mark.length, 1.0);
            }
        }
        assert!(cut >= 80, "{cut}");
        edit.end_stroke();
        assert!(edit.undo() && !edit.can_undo());
    }

    #[test]
    fn a_groom_must_be_inside_the_project() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for (path, why) in [("../outside.groom", "outside the allowed folder"), ("/outside.groom", "isn't a path relative")] {
            let error = HairEdit::open(root, "model.glb", path).err().unwrap();
            assert!(error.contains(why), "{error}");
        }
    }

    fn paints_and_undoes_a_guide_map(tool: HairTool, read: impl Fn(&crate::render3d::hair::GuideMark) -> u8) {
        let mut edit = edit();
        let before = edit.file();
        let brush = Brush { radius: 0.028, is_mirrored: false, ..Brush::default() };
        let from = Vec3::new(0.0, 0.12, 0.0);
        let to = from + Vec3::X * 0.018;
        assert!(edit.stroke(tool, &brush, from, to));
        edit.end_stroke();
        assert!(edit.style().marks.iter().any(|mark| read(mark) > 0));
        assert!(edit.undo() && !edit.can_undo());
        assert_eq!(edit.file(), before);
    }

    #[test]
    fn combing_can_stretch_a_guide_without_moving_its_root() {
        let mut edit = edit();
        let before = edit.style().clone();
        let brush = Brush { radius: 0.026, keeps_length: false, ..Brush::default() };
        let from = Vec3::new(0.0, 0.12, 0.0);
        assert!(edit.stroke(HairTool::Comb, &brush, from, from + Vec3::X * 0.025));
        edit.end_stroke();
        let points = edit.groom.points as usize;
        let mut stretched = false;
        for (old, current) in before.places.chunks_exact(points).zip(edit.style().places.chunks_exact(points)) {
            assert_eq!(old[0], current[0]);
            stretched |= old.windows(2).zip(current.windows(2)).any(|(a, b)| {
                (a[0].distance(a[1]) - b[0].distance(b[1])).abs() > 1.0e-4
            });
        }
        assert!(stretched && edit.undo());
        assert_eq!(edit.style().places, before.places);
    }

    #[test]
    fn locking_length_preserves_a_previously_stretched_guide() {
        let mut edit = edit();
        let brush = Brush { radius: 0.04, is_mirrored: false, ..Brush::default() };
        let at = Vec3::new(0.0, 0.12, 0.0);
        assert!(edit.stroke(HairTool::Comb, &Brush { keeps_length: false, ..brush }, at, at + Vec3::X * 0.024));
        edit.end_stroke();
        let original = edit.style().clone();
        assert!(edit.stroke(HairTool::Comb, &brush, at, at + Vec3::Z * 0.01));
        assert!(edit.stroke(HairTool::Smooth, &brush, at, at + Vec3::Z * 0.015));
        edit.end_stroke();
        let count = edit.groom.points as usize;
        for (before, after) in original.places.chunks_exact(count).zip(edit.style().places.chunks_exact(count)) {
            for (a, b) in before.windows(2).zip(after.windows(2)) {
                assert!((a[0].distance(a[1]) - b[0].distance(b[1])).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn a_cut_in_the_grown_end_does_not_cut_to_the_original_tip() {
        let mut edit = edit();
        let brush = Brush { radius: 0.008, is_mirrored: false, ..Brush::default() };
        let last = edit.groom.points as usize - 1;
        let tip = edit.style.places[last];
        let above = tip + Vec3::Y * 0.04;
        assert!(edit.stroke(HairTool::Grow, &brush, tip - Vec3::Y * 0.02, above));
        edit.end_stroke();
        let grown = edit.style.marks[0].length;
        assert!(grown > 1.08, "{grown}");
        let at = tip + Vec3::Y * ((grown - 1.0) * 0.05);
        assert!(edit.stroke(HairTool::Cut, &brush, at - Vec3::Z * 0.006, at + Vec3::Z * 0.006));
        edit.end_stroke();
        let shortened = edit.style.marks[0].length;
        assert!(shortened > 1.0 && shortened < grown, "{shortened} / {grown}");
    }

    #[test]
    fn brush_travel_is_independent_of_pointer_event_rate() {
        for tool in [HairTool::Grow, HairTool::Thicken, HairTool::Frizz, HairTool::Clump, HairTool::Wave] {
            let (mut fast, mut slow) = (edit(), edit());
            let brush = Brush { radius: 0.024, is_mirrored: false, ..Brush::default() };
            let middle = if tool == HairTool::Thicken { slow.strand_root(55).unwrap() } else { Vec3::new(0.0, 0.12, 0.0) };
            let from = middle - Vec3::X * 0.06;
            let to = middle + Vec3::X * 0.06;
            assert!(fast.stroke(tool, &brush, from, to));
            for at in 0..20 {
                slow.stroke(tool, &brush, from.lerp(to, at as f32 / 20.0), from.lerp(to, (at + 1) as f32 / 20.0));
            }
            for (a, b) in fast.style().marks.iter().zip(&slow.style().marks) {
                assert!((a.length - b.length).abs() < 0.02, "{} {}", a.length, b.length);
                assert!(a.density.abs_diff(b.density) <= 1 && a.frizz.abs_diff(b.frizz) <= 1
                    && a.clump.abs_diff(b.clump) <= 1 && a.wave.abs_diff(b.wave) <= 1);
            }
        }
    }

    #[test]
    fn clump_is_painted_on_guides_and_undoes_in_one_step() {
        paints_and_undoes_a_guide_map(HairTool::Clump, |mark| mark.clump);
    }

    #[test]
    fn wave_is_painted_on_guides_and_undoes_in_one_step() {
        paints_and_undoes_a_guide_map(HairTool::Wave, |mark| mark.wave);
    }

    #[test]
    fn frizz_is_painted_on_guides_and_undoes_in_one_step() {
        paints_and_undoes_a_guide_map(HairTool::Frizz, |mark| mark.frizz);
    }

    #[test]
    fn thinning_is_an_undoable_density_change() {
        let mut edit = edit();
        let original = edit.style().clone();
        let brush = Brush { radius: 0.022, is_mirrored: false, ..Brush::default() };
        let root = edit.strand_root(0).unwrap();
        let end = root + Vec3::X * 0.015;
        assert!(edit.stroke(HairTool::ThinOut, &brush, root, end));
        edit.end_stroke();
        assert!(original.marks.iter().zip(&edit.style().marks).any(|(from, to)| from.density > to.density));
        assert!(edit.undo() && !edit.can_undo());
        assert_eq!(original.marks, edit.style().marks);
    }

    #[test]
    fn thickening_paints_roots_and_can_be_reversed() {
        let mut edit = edit();
        let file = edit.file();
        let before = edit.style().clone();
        let brush = Brush { radius: 0.022, is_mirrored: false, ..Brush::default() };
        let root = edit.strand_root(0).unwrap();
        let to = root + Vec3::X * 0.02;
        assert!(!edit.stroke(HairTool::Thicken, &brush, root + Vec3::Y, to + Vec3::Y));
        assert!(edit.stroke(HairTool::Thicken, &brush, root, to));
        edit.end_stroke();
        let thicker = edit.style().clone();
        assert!(before.marks.iter().zip(&thicker.marks).any(|(a, b)| a.density < b.density));
        assert_eq!(before.places, thicker.places);
        assert!(edit.undo());
        assert_eq!(edit.file(), file);
        assert!(edit.stroke_with_reverse(HairTool::Thicken, &brush, root, to, true));
        edit.end_stroke();
        assert!(before.marks.iter().zip(&edit.style().marks).any(|(a, b)| a.density > b.density));
    }

    #[test]
    fn moving_a_handle_keeps_its_root_and_the_lengths_of_its_segments() {
        let mut edit = edit();
        let first = edit.file();
        let original = edit.style().clone();
        let brush = Brush { radius: 0.023, is_mirrored: false, ..Brush::default() };
        let (guide, mut handles) = edit.strand_handles(0).unwrap();
        let (index, _, at) = handles.nth(3).unwrap();
        drop(handles);
        assert!(!edit.move_handle(&brush, guide, 0, at));
        assert!(edit.move_handle(&brush, guide, index, at + Vec3::X * 0.017));
        assert!(edit.move_handle(&brush, guide, index, at + Vec3::X * 0.02));
        edit.end_stroke();
        let long = edit.groom.points as usize;
        let moved = edit.style();
        assert!(moved.places[index].distance(original.places[index]) > 0.005);
        for (old, new) in original.places.chunks_exact(long).zip(moved.places.chunks_exact(long)) {
            assert_eq!(old[0], new[0]);
            for (old, new) in old.windows(2).zip(new.windows(2)) {
                let from = old[0].distance(old[1]);
                let to = new[0].distance(new[1]);
                assert!((from - to).abs() <= from * 0.001);
            }
        }
        assert!(edit.undo() && !edit.can_undo());
        assert_eq!(edit.file(), first);
    }

    #[test]
    fn choosing_an_entry_restores_that_stroke_and_new_edits_replace_redo() {
        let mut edit = edit();
        let first = edit.file();
        let brush = Brush { radius: 0.05, ..Brush::default() };
        let at = Vec3::new(0.0, 0.12, 0.0);
        assert!(edit.stroke(HairTool::Comb, &brush, at, at + Vec3::Z * 0.012));
        edit.end_stroke();
        let middle = edit.file();
        edit.begin_named_stroke("Grow the front");
        assert!(edit.stroke(HairTool::Grow, &brush, at, at + Vec3::X * 0.008));
        let last = edit.file();
        assert_eq!(edit.history_names().collect::<Vec<_>>(), ["Comb", "Grow the front"]);
        assert_eq!(edit.history_position(), 2);
        assert!(edit.go_to_history(0));
        assert_eq!(edit.file(), first);
        assert!(edit.go_to_history(2));
        assert_eq!(edit.file(), last);
        assert!(edit.go_to_history(1));
        assert_eq!(edit.file(), middle);
        assert!(edit.stroke(HairTool::Cut, &brush, at, at));
        edit.end_stroke();
        assert_eq!(edit.history_names().collect::<Vec<_>>(), ["Comb", "Cut"]);
        let amount = edit.history_entries().last().unwrap().1.unwrap();
        assert!(amount.starts_with('−') && amount.ends_with(" cm"), "{amount}");
        assert!(!edit.can_redo());
    }

    #[test]
    fn a_brush_history_entry_names_the_region_most_strands_changed_in() {
        let mut edit = edit();
        edit.strand_regions.fill(HairRegion::Sides);
        edit.strand_regions[0] = HairRegion::Fringe;
        let at = edit.groom.place(3);
        let brush = Brush { radius: 0.022, is_mirrored: false, ..Brush::default() };
        edit.begin_region_stroke(HairTool::Comb);
        assert!(edit.stroke(HairTool::Comb, &brush, at, at + Vec3::Z * 0.012));
        edit.end_stroke();
        assert_eq!(edit.history_names().collect::<Vec<_>>(), ["Comb Sides"]);
    }

    #[test]
    fn region_adjustments_leave_its_neighbors_alone_and_undo_together() {
        let mut edit = edit();
        let one = edit.strand_region(0).unwrap();
        let before = edit.style().clone();
        let file = edit.file();
        assert!(edit.set_region(one, Some(0.8), None));
        assert!(edit.set_region(one, None, Some(0.5)));
        edit.end_stroke();
        for (region, (old, mark)) in edit.regions.iter().zip(before.marks.iter().zip(&edit.style().marks)) {
            if *region == one {
                assert!((mark.length - 0.8).abs() < 1.0e-5 && mark.density == DENSE / 2);
            } else {
                assert_eq!(mark, old);
            }
        }
        assert_eq!(before.places, edit.style().places);
        assert!(edit.undo() && !edit.can_undo());
        assert_eq!(file, edit.file());
    }

    #[test]
    fn growing_hair_is_one_undoable_stroke() {
        let mut edit = edit();
        let initial = edit.style().clone();
        let initial_file = edit.file();
        let brush = Brush { radius: 0.033, is_mirrored: false, ..Brush::default() };
        let from = Vec3::new(0.0, 0.12, 0.0);
        let to = from + Vec3::X * 0.015;
        assert!(!edit.stroke(HairTool::Grow, &brush, from, from));
        assert!(edit.stroke(HairTool::Grow, &brush, from, to));
        assert!(edit.stroke(HairTool::Grow, &brush, to, to + Vec3::Z * 0.018));
        edit.end_stroke();
        let grown = edit.style().clone();
        assert_eq!(initial.places, grown.places);
        assert!(grown.marks.iter().any(|mark| (1.01..1.5).contains(&mark.length)));
        assert!(grown.marks.iter().all(|mark| mark.length >= 1.0));
        assert!(edit.undo() && !edit.can_undo());
        assert_eq!(edit.file(), initial_file);
        assert!(edit.redo() && edit.style().marks == grown.marks);
    }

    #[test]
    fn strokes_are_undone_and_saved() {
        let mut edit = edit();
        let (plain, untouched) = (edit.style().clone(), edit.file());
        assert!(!edit.is_changed() && !edit.can_undo() && !edit.undo());
        let brush = Brush { radius: 0.04, ..Brush::default() };
        // Several moves are one step.
        for at in 0..5 {
            let from = Vec3::new(0.0, 0.12, at as f32 * 0.01);
            assert!(edit.stroke(HairTool::Comb, &brush, from, from + Vec3::Z * 0.01));
        }
        edit.end_stroke();
        assert!(edit.is_changed() && edit.is_shading());
        let combed = edit.file();
        assert!(!edit.is_shading() && combed != untouched);
        edit.was_saved();
        assert!(!edit.is_changed());
        let back = Groom::read(&combed).unwrap();
        assert!(back.style.as_ref() == Some(edit.style()) && back.places == edit.groom().places, "the hair as it was made is in the file too");

        assert!(edit.stroke(HairTool::Cut, &brush, Vec3::new(-0.05, 0.1, 0.0), Vec3::new(0.05, 0.1, 0.0)));
        edit.cancel_stroke();
        assert!(!edit.is_changed() && edit.undo.len() == 1);
        assert!(edit.stroke(HairTool::Cut, &brush, Vec3::new(-0.05, 0.1, 0.0), Vec3::new(0.05, 0.1, 0.0)));
        // Undo ends a stroke that is still held.
        assert!(edit.undo() && !edit.is_changed() && edit.can_redo());
        assert!(edit.file() == combed, "Undo doesn't give the same file");
        assert!(edit.undo() && !edit.can_undo() && edit.style().places == plain.places);
        assert!(edit.file() == untouched, "Undo of everything doesn't give the file as it was");
        assert!(edit.redo() && edit.redo() && !edit.redo());
        assert!(edit.style().marks.iter().any(|mark| mark.length < 1.0));
        // A move in the air is no step.
        assert!(!edit.stroke(HairTool::Comb, &brush, Vec3::ONE, Vec3::ONE * 1.1));
        edit.end_stroke();
        assert_eq!(edit.undo.len(), 2);
        // The shade comes by itself while a window asks for it.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while edit.is_shading() {
            edit.poll();
            assert!(std::time::Instant::now() < end, "no shade comes");
            std::thread::yield_now();
        }
        assert!(edit.style().shade.is_some());
        // Hair that is saved with changes goes on from there.
        let file = edit.file();
        let mut again = HairEdit::new(Groom::read(&file).unwrap(), &[]);
        assert!(!again.is_changed() && again.style() == edit.style() && again.file() == file);
    }
}

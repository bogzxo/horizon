//! Pages of what may come into view from one frame to the next, see [`Soon`]. The shaders ask only for what they draw, and the pieces
//! of something that breaks would have holes until that is there: at its coarser levels many of them are gone.

use horizon_nanite::gpu::GpuClusterHeader;
use horizon_nanite::page::is_root;

use super::*;
use crate::view::{lod_scale, render_size};
use crate::{Projection3D, Soon, View3D};

/// The part of the heap that such pages take at most, those included that are in view already.
pub(super) const SHARE: u32 = 8;
/// It can be shown as soon as it is no more than so many times coarser than it should be. That is a pixel or two, and the rest comes
/// a few frames later as it does for everything else.
const COARSER: f32 = 2.0;

/// The largest error that something may have if one of a mesh's pages isn't there, page by page. A page can't be there without those that
/// it needs, which come before it, so they count as much as it does.
pub(super) fn errors(asset: &dyn MeshAsset) -> Vec<f32> {
    let of = |page: &HMeshPage| {
        let first = page.first_cluster as usize;
        let clusters: &[GpuClusterHeader] = asset.clusters().get(first..first + page.cluster_count as usize).unwrap_or_default();
        clusters.iter().map(|cluster| if is_root(cluster) { f32::INFINITY } else { cluster.parent_error }).fold(0.0, f32::max)
    };
    let mut errors: Vec<f32> = asset.pages().iter().map(of).collect();
    for (at, page) in asset.pages().iter().enumerate().rev() {
        let first = page.first_parent as usize;
        for parent in asset.page_parents().get(first..first + page.parent_count as usize).unwrap_or_default() {
            if let Some(&own) = errors.get(at) && let Some(error) = errors.get_mut(*parent as usize) {
                *error = error.max(own);
            }
        }
    }
    errors
}

/// The error in the mesh's own size that this view allows. Something with bones has one distance for all of it, as in cull.wgsl.
fn allowed(view: &View3D, soon: &Soon) -> f32 {
    let camera = &view.camera;
    let scale = (soon.scale * lod_scale(camera, render_size(view)[1], view.settings.threshold_px)).max(f32::MIN_POSITIVE);
    if matches!(camera.projection, Projection3D::Orthographic { .. }) {
        return 1.0 / scale;
    }
    let nearest = (camera.position.distance(soon.middle) - soon.radius).max(camera.near);
    let far = view.settings.lod_distance;
    let grows = if far > 0.0 { 1.0 / far.max(1e-3) } else { 0.0 };
    nearest * (nearest * grows).max(1.0) / scale
}

/// What was asked for ahead in the last frame.
#[derive(Default)]
pub(super) struct Ahead {
    /// Who has all it needs.
    pub ready: Vec<u64>,
    /// Who can't be drawn at all, because not even its coarsest level is there.
    pub absent: Vec<u64>,
    /// How many pages were asked for or kept.
    pub pages: u32,
    /// By virtual page, the last turn that counted it. Equal things share their pages.
    counted: Vec<u32>,
    turn: u32,
}

impl Stream {
    /// Keeps the pages that things need which may come into view, and asks for those that aren't there, after all that is in view. The
    /// first ones in the list go first, until their share of the heap is used up. All of them get what they need to be shown before one gets
    /// more than that.
    pub(super) fn look_ahead(&mut self, scene: &SceneResources, world: &RenderWorld3D) {
        let Self { ahead_of_view: ahead, residency: Some(residency), meshes, entries, wanted, frame, pages, .. } = self else { return };
        ahead.ready.clear();
        ahead.absent.clear();
        ahead.pages = 0;
        if world.soon.is_empty() {
            return;
        }
        ahead.turn = ahead.turn.wrapping_add(1);
        ahead.counted.resize(pages.end() as usize, 0);
        let most = scene.most_heap_pages / SHARE;
        for (soon, coarser) in [COARSER, 1.0].into_iter().flat_map(|coarser| world.soon.iter().map(move |soon| (soon, coarser))) {
            let shown = entries.get(&soon.mesh.0).and_then(|entry| entry.shown);
            let Some(mesh) = shown.and_then(|id| meshes[id as usize].as_ref()) else {
                if coarser == COARSER {
                    ahead.absent.push(soon.id);
                }
                continue;
            };
            let allowed = world.views.iter().map(|view| allowed(view, soon)).fold(f32::INFINITY, f32::min);
            let mut is_ready = true;
            for (page, error) in mesh.pages.clone().zip(&mesh.errors).filter(|(_, error)| **error > allowed * coarser) {
                let is_there = residency.is_resident(page) || residency.is_broken(page);
                let is_kept = mesh.coarsest.pages().contains(&page);
                let counted = &mut ahead.counted[page as usize];
                if !is_kept && *counted != ahead.turn && ahead.pages < most {
                    *counted = ahead.turn;
                    ahead.pages += 1;
                    residency.stamp(page, *frame);
                    if !is_there {
                        // Whoever is broken already would be in view if it could.
                        let (flag, urgent) = if soon.now { (0, f32::MAX) } else { (REQUEST_AHEAD, error / allowed) };
                        wanted.push([page | flag, urgent.min(f32::MAX).to_bits()]);
                    }
                }
                is_ready &= is_there;
            }
            if is_ready && coarser == COARSER {
                ahead.ready.push(soon.id);
            }
        }
    }

    /// Who of [`RenderWorld3D::soon`] can be drawn without holes from the next frame on.
    pub fn ready(&self) -> &[u64] {
        &self.ahead_of_view.ready
    }

    /// Who of them can't be drawn at all yet.
    pub fn absent(&self) -> &[u64] {
        &self.ahead_of_view.absent
    }
}

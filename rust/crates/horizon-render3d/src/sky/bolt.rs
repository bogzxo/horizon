//! A bolt of lightning: its pieces on the screen, for bolt.wgsl. The light that it throws on the world isn't here. That is a share
//! of the light of the sky, see [`LightShares`](crate::LightShares).

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};
use horizon_nature::{BOLT_PIECES, BoltPiece};

use crate::api::Camera;
use crate::view::view_projection;

/// So many pieces right after each other have edges of their own, and a pixel only looks at those that are near it.
const STRETCH: usize = 16;
const STRETCHES: usize = BOLT_PIECES.div_ceil(STRETCH);
/// Metres that the main channel seems to be wide at the cloud. It is a finger wide, and so bright that nobody sees it that thin.
const WIDE: f32 = 0.6;
/// Of the height of the viewport, how far its light is seen in the air around it.
const HALO: f32 = 0.05;
/// Metres before the camera from which on a piece is drawn.
const NEAREST: f32 = 1.0;

/// One that is seen in this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bolt {
    /// Where it comes down, in the world.
    pub at: Vec3,
    /// Seen from there, at most [`BOLT_PIECES`] of them. The first one begins in the cloud.
    pub pieces: Vec<BoltPiece>,
    /// Candela a square metre, of the bolt and of the clouds around its beginning.
    pub light: f32,
    pub glow: f32,
}

/// `Bolt` in bolt.wgsl. It has 15 KB, so it belongs on the heap.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(super) struct GpuBolt {
    pub count: u32,
    light: f32,
    glow: f32,
    halo: f32,
    edges: [f32; 4],
    toward: [f32; 3],
    pad: f32,
    stretches: [[f32; 4]; STRETCHES],
    pieces: [[GpuPiece; STRETCH]; STRETCHES],
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
struct GpuPiece {
    ends: [f32; 4],
    wide: f32,
    strong: f32,
    pad: [f32; 2],
}

impl Bolt {
    /// On a viewport of this many pixels. `out` is full of zeros before.
    pub(super) fn on_screen(&self, camera: &Camera, [width, height]: [u32; 2], out: &mut GpuBolt) {
        let Some(first) = self.pieces.first() else { return };
        let size = Vec2::new(width as f32, height as f32);
        let clip = view_projection(camera, size.x / size.y.max(1.0), Vec2::ZERO);
        // Pixels that a metre has right before the camera.
        let metre = clip.row(1).truncate().length() * size.y * 0.5;
        let from_eye = self.at - camera.position;
        (out.light, out.glow, out.halo) = (self.light, self.glow, HALO * size.y);
        out.toward = (from_eye + first.from).normalize_or_zero().to_array();
        let nowhere = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        let around = |(low, high): (Vec2, Vec2)| {
            // Nothing is left of -1, so a pixel passes by what isn't seen.
            if low.x > high.x { return [0.0, 0.0, -1.0, -1.0] }
            let [low, high] = [low - HALO * size.y, high + HALO * size.y];
            [low.x, low.y, high.x, high.y]
        };
        let mut all = nowhere;
        let stretches = out.stretches.iter_mut().zip(&mut out.pieces);
        for (pieces, (edges, places)) in self.pieces.chunks(STRETCH).zip(stretches) {
            let mut its = nowhere;
            for (piece, place) in pieces.iter().zip(places) {
                let Some([a, b]) = before_camera(&clip, from_eye + piece.from, from_eye + piece.to) else { continue };
                let pixel = |at: Vec4| (Vec2::new(at.x, -at.y) / at.w * 0.5 + 0.5) * size;
                let ends = [pixel(a), pixel(b)];
                if !ends.iter().all(|end| end.is_finite()) {
                    continue;
                }
                let far = 0.5 * (a.w + b.w);
                *place = GpuPiece {
                    ends: [ends[0].x, ends[0].y, ends[1].x, ends[1].y],
                    wide: 0.5 * WIDE * piece.wide * metre / far,
                    strong: piece.strong,
                    pad: [0.0; 2],
                };
                its = ends.iter().fold(its, |(low, high), end| (low.min(*end), high.max(*end)));
            }
            *edges = around(its);
            all = (all.0.min(its.0), all.1.max(its.1));
            out.count += 1;
        }
        out.edges = around(all);
    }
}

/// Both ends in clip space, without what lies behind the camera.
fn before_camera(clip: &Mat4, from: Vec3, to: Vec3) -> Option<[Vec4; 2]> {
    let [a, b] = [from, to].map(|end| *clip * end.extend(1.0));
    let cut = |inside: Vec4, outside: Vec4| inside + (outside - inside) * ((inside.w - NEAREST) / (inside.w - outside.w));
    match (a.w >= NEAREST, b.w >= NEAREST) {
        (true, true) => Some([a, b]),
        (true, false) => Some([a, cut(a, b)]),
        (false, true) => Some([cut(b, a), b]),
        (false, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;
    use crate::Projection3D;

    fn eye() -> Camera {
        Camera { position: Vec3::new(5.0, 2.0, 0.0), rotation: Quat::IDENTITY, projection: Projection3D::Perspective { fov: 60.0 }, near: 0.1 }
    }

    fn seen(bolt: &Bolt, size: [u32; 2]) -> Box<GpuBolt> {
        let mut out = Box::new(GpuBolt::zeroed());
        bolt.on_screen(&eye(), size, &mut out);
        out
    }

    fn piece(from: Vec3, to: Vec3) -> BoltPiece {
        BoltPiece { from, to, strong: 1.0, wide: 1.0 }
    }

    const NOT_SEEN: [f32; 4] = [0.0, 0.0, -1.0, -1.0];

    #[test]
    fn a_bolt_is_where_it_is_seen() {
        let pieces = vec![piece(Vec3::Y * 400.0, Vec3::Y * 200.0), piece(Vec3::Y * 200.0, Vec3::ZERO)];
        let bolt = Bolt { at: Vec3::new(5.0, 2.0, -1000.0), pieces, light: 9.0, glow: 1.0 };
        let there = seen(&bolt, [1600, 900]);
        assert_eq!((there.count, size_of::<GpuBolt>()), (1, 48 + (16 + 32 * STRETCH) * STRETCHES));
        let [x, top, x_too, middle] = there.pieces[0][0].ends;
        assert!((x - 800.0).abs() < 0.01 && (x_too - 800.0).abs() < 0.01 && top < middle);
        // It comes down at the height of the eye, a kilometre away.
        assert!((there.pieces[0][1].ends[3] - 450.0).abs() < 0.01);
        let metre = 450.0 / 30.0_f32.to_radians().tan() / 1000.0;
        assert!((450.0 - middle - 200.0 * metre).abs() < 0.1 && (there.pieces[0][0].wide - 0.5 * WIDE * metre).abs() < 0.001);
        assert!(there.edges[1] < top && there.edges[3] > 450.0 && there.stretches[0] == there.edges);
        assert!(there.toward[2] < -0.9 && there.toward[1] > 0.3);
    }

    /// A pixel looks only at the stretches around it, so each has to hold all of its pieces with their light.
    #[test]
    fn each_stretch_of_a_bolt_has_its_own_edges() {
        let strike = horizon_nature::Strike { number: 3, ground: horizon_nature::Ground::At(Vec3::ZERO), begun: 0.0 };
        let bolt = Bolt { at: Vec3::new(5.0, 0.0, -900.0), pieces: strike.bolt(900.0, 1.0), light: 9.0, glow: 1.0 };
        let there = seen(&bolt, [1920, 1080]);
        assert_eq!((there.count as usize, bolt.pieces.len()), (STRETCHES, STRETCHES * STRETCH));
        let mut taken = 0.0;
        for (edges, pieces) in there.stretches.iter().zip(&there.pieces) {
            for [x, y] in pieces.iter().flat_map(|piece| [[piece.ends[0], piece.ends[1]], [piece.ends[2], piece.ends[3]]]) {
                assert!(x - edges[0] >= there.halo - 0.01 && edges[2] - x >= there.halo - 0.01);
                assert!(y - edges[1] >= there.halo - 0.01 && edges[3] - y >= there.halo - 0.01);
            }
            assert!(edges[0] >= there.edges[0] && edges[1] >= there.edges[1] && edges[2] <= there.edges[2] && edges[3] <= there.edges[3]);
            taken += (edges[2] - edges[0]) * (edges[3] - edges[1]);
        }
        let all = (there.edges[2] - there.edges[0]) * (there.edges[3] - there.edges[1]);
        println!("a pixel in the bolt's edges looks at {} stretches on average", taken / all);
        assert!(taken / all < 5.0);
    }

    #[test]
    fn what_lies_behind_the_camera_is_cut_off() {
        let over = vec![piece(Vec3::new(0.0, 300.0, -400.0), Vec3::new(0.0, 100.0, 400.0))];
        let bolt = Bolt { at: Vec3::ZERO, pieces: over.clone(), light: 1.0, glow: 1.0 };
        let there = seen(&bolt, [800, 600]);
        assert_eq!(there.count, 1);
        assert!(there.pieces[0][0].ends.iter().all(|end| end.is_finite()) && there.pieces[0][0].wide > 0.0);
        let behind = Bolt { at: Vec3::Z * 900.0, pieces: over, ..bolt };
        let there = seen(&behind, [800, 600]);
        // Only the clouds are lit.
        assert_eq!((there.count, there.pieces[0][0], there.edges, there.stretches[0]), (1, GpuPiece::default(), NOT_SEEN, NOT_SEEN));
        assert_eq!(seen(&Bolt::default(), [800, 600]).count, 0);
    }
}

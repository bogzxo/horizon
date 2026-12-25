//! A bolt of lightning: its pieces on the screen, for bolt.wgsl. The light that it throws on the world isn't here. That is a share
//! of the light of the sky, see [`LightShares`](crate::LightShares).

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec2, Vec3, Vec4};

use crate::api::Camera;
use crate::view::view_projection;

pub const MOST_PIECES: usize = 64;
/// Metres that a bolt seems to be wide. The channel itself is a finger wide, and so bright that nobody sees it that thin.
const WIDE: f32 = 1.6;
/// Of the height of the picture, how far its light is seen in the air around it.
const HALO: f32 = 0.05;
/// Metres before the camera from which on a piece is drawn.
const NEAREST: f32 = 1.0;

/// One that is seen in this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bolt {
    /// Where it comes down, in the world.
    pub at: Vec3,
    /// From and to, seen from there, and how bright and wide each is for the brightest, at most [`MOST_PIECES`] of them. The first
    /// one begins in the cloud.
    pub pieces: Vec<(Vec3, Vec3, f32)>,
    /// Candela a square metre, of the bolt and of the clouds around its beginning.
    pub light: f32,
    pub glow: f32,
}

/// `Bolt` in bolt.wgsl.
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
    pieces: [GpuPiece; MOST_PIECES],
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
    /// On a screen of this many pixels.
    pub(super) fn on_screen(&self, camera: &Camera, [width, height]: [u32; 2]) -> GpuBolt {
        let mut out = GpuBolt::zeroed();
        let Some(first) = self.pieces.first() else { return out };
        let size = Vec2::new(width as f32, height as f32);
        let clip = view_projection(camera, size.x / size.y.max(1.0), Vec2::ZERO);
        // Pixels that a metre has right before the camera.
        let metre = clip.row(1).truncate().length() * size.y * 0.5;
        let from_eye = self.at - camera.position;
        (out.light, out.glow, out.halo) = (self.light, self.glow, HALO * size.y);
        out.toward = (from_eye + first.0).normalize_or_zero().to_array();
        let (mut low, mut high) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        let mut count = 0;
        for (from, to, strong) in self.pieces.iter().take(MOST_PIECES) {
            let Some([a, b]) = before_camera(&clip, from_eye + *from, from_eye + *to) else { continue };
            let pixel = |at: Vec4| (Vec2::new(at.x, -at.y) / at.w * 0.5 + 0.5) * size;
            let ends = [pixel(a), pixel(b)];
            let far = 0.5 * (a.w + b.w);
            let piece = GpuPiece {
                ends: [ends[0].x, ends[0].y, ends[1].x, ends[1].y],
                wide: 0.5 * WIDE * strong * metre / far,
                strong: *strong,
                pad: [0.0; 2],
            };
            if !piece.ends.iter().all(|end| end.is_finite()) {
                continue;
            }
            for end in ends {
                (low, high) = (low.min(end), high.max(end));
            }
            out.pieces[count] = piece;
            count += 1;
        }
        // The clouds are lit too when the bolt itself isn't in the picture, so the count is never 0.
        out.count = count.max(1) as u32;
        if count > 0 {
            let [low, high] = [low - out.halo, high + out.halo];
            out.edges = [low.x, low.y, high.x, high.y];
        }
        out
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

    #[test]
    fn a_bolt_is_where_it_is_seen() {
        let pieces = vec![(Vec3::Y * 400.0, Vec3::Y * 200.0, 1.0), (Vec3::Y * 200.0, Vec3::ZERO, 1.0)];
        let bolt = Bolt { at: Vec3::new(5.0, 2.0, -1000.0), pieces, light: 9.0, glow: 1.0 };
        let there = bolt.on_screen(&eye(), [1600, 900]);
        assert_eq!((there.count, size_of::<GpuBolt>()), (2, 48 + 32 * MOST_PIECES));
        let [x, top, x_too, middle] = there.pieces[0].ends;
        assert!((x - 800.0).abs() < 0.01 && (x_too - 800.0).abs() < 0.01 && top < middle);
        // It comes down at the height of the eye, a kilometre away.
        assert!((there.pieces[1].ends[3] - 450.0).abs() < 0.01);
        let metre = 450.0 / 30.0_f32.to_radians().tan() / 1000.0;
        assert!((450.0 - middle - 200.0 * metre).abs() < 0.1 && (there.pieces[0].wide - 0.5 * WIDE * metre).abs() < 0.001);
        assert!(there.edges[1] < top && there.edges[3] > 450.0);
        assert!(there.toward[2] < -0.9 && there.toward[1] > 0.3);
    }

    #[test]
    fn what_lies_behind_the_camera_is_cut_off() {
        let over = vec![(Vec3::new(0.0, 300.0, -400.0), Vec3::new(0.0, 100.0, 400.0), 1.0)];
        let bolt = Bolt { at: Vec3::ZERO, pieces: over.clone(), light: 1.0, glow: 1.0 };
        let there = bolt.on_screen(&eye(), [800, 600]);
        assert_eq!(there.count, 1);
        assert!(there.pieces[0].ends.iter().all(|end| end.is_finite()) && there.pieces[0].wide > 0.0);
        let behind = Bolt { at: Vec3::Z * 900.0, pieces: over, ..bolt };
        let there = behind.on_screen(&eye(), [800, 600]);
        assert_eq!((there.count, there.pieces[0], there.edges), (1, GpuPiece::default(), [0.0; 4]), "only the clouds are lit");
        assert_eq!(Bolt::default().on_screen(&eye(), [800, 600]).count, 0);
    }
}

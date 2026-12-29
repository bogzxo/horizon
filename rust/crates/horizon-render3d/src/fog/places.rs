//! A bit per nearby volume in each of 16 by 9 screen tiles. Position and
//! orientation come from the world. All shader arithmetic is relative to the eye.
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec2, Vec3};
use horizon_nanite::gpu::GpuFroxelView;

use crate::{FogShape3D, FogVolume3D, RenderWorld3D, particles::Look};

const LIMIT: usize = 32;
const FAR: f32 = 3840.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct Region {
    centre: [f32; 3],
    density: f32,
    turns: [f32; 4],
    inverse: [f32; 3],
    flags: u32, // bit 0 for a sphere, bit 1 for moisture shared with the surrounding air
    color: [f32; 3],
    edge: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub(super) struct Places {
    pub tiles: [[u32; 4]; 36],
    regions: [Region; LIMIT],
}

fn moisture(world: &RenderWorld3D) -> f32 {
    let wet = world.weather.as_ref().map_or(0.0, |w| w.wetness.max(w.rain));
    let height = -world.environment.sun_direction[1];
    let morning = if world.environment.sun_color.iter().any(|&c| c > 0.0) {
        (1.0 - height * 2.0).min((height + 0.1) * 10.0).max(0.0)
    } else {
        0.0
    };
    (wet + morning).min(1.0)
}

pub(super) fn needed(world: &RenderWorld3D) -> bool {
    world.environment.fog_density > 0.0 || has_regions(world)
}

pub(super) fn has_regions(world: &RenderWorld3D) -> bool {
    world.fog_volumes.iter().any(|v| v.density > 0.0)
        || world.emitters.iter().any(|e| e.look == Look::Smoke && !e.follows && e.born > 0.0)
        || world.waters.iter().any(|w| w.river.is_some())
        || (crate::trial::AUTO_MIST.on() && ((!world.waters.is_empty() && moisture(world) > 0.0) || hollows(world)))
}

fn hollows(world: &RenderWorld3D) -> bool {
    let sun = -world.environment.sun_direction[1];
    world.sun_ground.is_some() && (world.weather.as_ref().is_some_and(|w| w.wetness.max(w.rain) > 0.0)
        || (sun > -0.10 && sun < 0.70 && world.environment.sun_color.iter().any(|&c| c > 0.0)))
}

impl Places {
    pub(super) fn empty(&self, world: &RenderWorld3D) -> bool {
        !(crate::trial::AUTO_MIST.on() && hollows(world)) && self.tiles.iter().flatten().all(|&bits| bits == 0)
    }
}

fn bounds(view: &GpuFroxelView, centre: Vec3, radius: f32) -> Option<[usize; 4]> {
    let p = Mat4::from_cols_array_2d(&view.view).transform_vector3(centre);
    let near = -p.z - radius;
    let far = -p.z + radius;
    if near > FAR || far <= 0.0 { return None; }
    let half = Vec2::from(view.tan_half);
    let lo = p.truncate() * Vec2::new(1.0, -1.0) - radius;
    let hi = lo + radius * 2.0;
    let (lo, hi) = if half.x < 0.0 {
        (lo / -half, hi / -half)
    } else {
        let z = near.max(0.001);
        ((lo / z).min(lo / far) / half, (hi / z).max(hi / far) / half)
    };
    if lo.max_element() > 1.0 || hi.min_element() < -1.0 { return None; }
    let tile = |v: Vec2| ((v + 1.0) * Vec2::new(8.0, 4.5)).as_uvec2();
    let a = tile(lo);
    let b = tile(hi);
    Some([a.x.min(15) as usize, a.y.min(8) as usize, b.x.min(15) as usize, b.y.min(8) as usize])
}

pub(super) fn collect(world: &RenderWorld3D, camera: Vec3, view: &GpuFroxelView) -> Places {
    let mut out = Places::zeroed();
    let mut count = 0;
    let mut costs = [f32::INFINITY; LIMIT];
    let mut put = |v: FogVolume3D, priority: f32, water: bool| {
        if !(v.density > 0.0 && v.size.min_element() > 0.0 && v.position.is_finite() && v.size.is_finite()
            && v.rotation.is_normalized() && v.density.is_finite() && v.color.is_finite() && v.edge_fade.is_finite()) { return; }
        let p = v.position - camera;
        let radius = 0.5 * v.size.length();
        let Some([x0, y0, x1, y1]) = bounds(view, p, radius) else { return };
        let cost = priority + (p.length() - radius).max(0.0);
        let i = if count < LIMIT {
            count += 1;
            count - 1
        } else {
            let mut worst = 0;
            for j in 1..LIMIT {
                if costs[j] > costs[worst] { worst = j; }
            }
            if cost >= costs[worst] { return; }
            for row in &mut out.tiles {
                for cell in row { *cell &= !(1u32 << worst); }
            }
            worst
        };
        costs[i] = cost;
        out.regions[i] = Region {
            centre: p.into(), density: v.density.min(20.0), turns: v.rotation.conjugate().to_array(),
            inverse: (v.size.max(Vec3::splat(0.001)).recip() * 2.0).into(),
            flags: u32::from(v.shape == FogShape3D::Sphere) | (u32::from(water) << 1),
            color: v.color.clamp(Vec3::ZERO, Vec3::ONE).into(), edge: v.edge_fade.clamp(0.001, 1.0),
        };
        for y in y0..=y1 {
            for x in x0..=x1 { out.tiles[y * 4 + x / 4][x % 4] |= 1u32 << i; }
        }
    };
    for &v in &world.fog_volumes { put(v, 0.0, false); }
    for emitter in &world.emitters {
        if emitter.look != Look::Smoke || emitter.follows || emitter.born <= 0.0 { continue; }
        let age = emitter.lifetime.max(0.0).min(emitter.since.max(0.0));
        let radius = emitter.start_size.max(emitter.end_size) + emitter.size.max_element() * 0.5;
        let travel = emitter.direction.normalize_or_zero() * emitter.speed * age;
        let color = Vec3::from_array(emitter.start_color[..3].try_into().unwrap());
        let weight = (emitter.born as f32).min(emitter.rate * age + emitter.thrown as f32);
        let density = emitter.start_color[3] * weight.min(48.0) * 0.004 / radius.max(0.25);
        put(FogVolume3D {
            shape: FogShape3D::Sphere, position: Vec3::from(emitter.place.translation) + travel * 0.5,
            size: travel.abs() + Vec3::splat(radius * 2.0), density, color, edge_fade: 1.0, ..Default::default()
        }, 8192.0, false);
    }
    let moisture = if crate::trial::AUTO_MIST.on() { moisture(world) } else { 0.0 };
    for water in &world.waters {
        // Spray and river mist are near-field detail. Beyond the transition
        // the valley grid already supplies the broad layer above the water.
        let river = water.river.is_some();
        let half = if river { water.size * 0.5 } else { Vec3::splat(water.size.length() * 0.5) };
        let distance = (water.position - camera).abs() - half;
        if distance.max_element() > if river { 320.0 } else { FAR } { continue; }
        let mist = FogVolume3D {
            shape: if water.is_disc { FogShape3D::Sphere } else { FogShape3D::Box },
            position: water.position + Vec3::Y, rotation: Quat::from_rotation_y(water.turn),
            size: Vec3::new(water.size.x, 9.0, water.size.z),
            density: 0.002 * moisture, color: Vec3::new(0.82, 0.93, 1.0), edge_fade: 0.72,
        };
        let Some(cuts) = &water.river else { put(mist, 16384.0, true); continue };
        for pair in cuts.windows(2) {
            let [a, b] = [&pair[0], &pair[1]];
            let centre = (a.middle + b.middle) * 0.5 + Vec3::Y;
            let distance = (centre - camera).length_squared();
            if distance >= 320.0 * 320.0 || a.own <= 0.0 { continue; }
            let fade = ((320.0 - distance.sqrt()) / 80.0).min(1.0);
            let delta = b.middle - a.middle;
            let spray = ((-a.slope - 0.18) * a.turbulence * a.speed * 0.1).clamp(0.0, 1.0);
            if spray == 0.0 && moisture <= 0.0 { continue; }
            let width = (a.half + b.half).max(1.0);
            let length = delta.length();
            put(FogVolume3D {
                shape: FogShape3D::Sphere, position: centre,
                rotation: Quat::from_rotation_arc(Vec3::Z, delta.try_normalize().unwrap_or(Vec3::Z)),
                size: Vec3::new(width, 7.0 + 6.0 * spray, length * 1.65),
                density: (mist.density + 0.04 * spray) * a.own * fade, ..mist
            }, if spray > 0.0 { 8192.0 } else { 16384.0 }, true);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> GpuFroxelView {
        GpuFroxelView { view: Mat4::IDENTITY.to_cols_array_2d(), tan_half: [1.0, 1.0], ..GpuFroxelView::zeroed() }
    }

    #[test]
    fn behind_the_eye_is_empty_and_a_volume_around_it_reaches_every_tile() {
        let mut camera = view();
        assert!(bounds(&camera, Vec3::Z * 2.0, 1.0).is_none());
        assert_eq!(bounds(&camera, Vec3::ZERO, 1.0), Some([0, 0, 15, 8]));
        assert!(bounds(&camera, Vec3::NEG_Z * (FAR + 2.0), 1.0).is_none());
        camera.tan_half = [-4.0, -3.0];
        assert!(bounds(&camera, Vec3::new(-5.0, 0.0, -8.0), 0.5).is_none());
    }

    #[test]
    fn smoke_and_whitewater_are_local_and_clear_water_does_not_glow() {
        use crate::{particles::Emitter, water::Water};
        use horizon_nature::Stretch;
        let mut world = RenderWorld3D::default();
        world.environment.sun_direction = [0.0, -1.0, 0.0];
        let a = Stretch {
            middle: Vec3::new(0.0, 0.0, -8.0), half: 2.0, speed: 5.0,
            turbulence: 1.0, slope: -0.68, own: 1.0, ..Default::default()
        };
        let b = Stretch { middle: Vec3::new(0.0, -2.0, -11.0), ..a };
        world.waters.push(Water { position: a.middle, ..Default::default() });
        assert_eq!(collect(&world, Vec3::ZERO, &view()).tiles, [[0; 4]; 36]);
        world.waters.push(Water { position: a.middle, river: Some(vec![a, b].into()), ..Default::default() });
        world.emitters.push(Emitter {
            look: Look::Smoke, born: 8.0, since: 0.5, speed: 2.0, rate: 16.0, ..Default::default()
        });
        let v = collect(&world, Vec3::ZERO, &view());
        assert_eq!(v.regions[0].centre, [0.0, 0.5, 0.0]);
        assert_eq!(v.regions[1].centre, [0.0, 0.0, -9.5]);
        assert_eq!(v.regions[0].flags, 1);
        assert_eq!(v.regions[1].flags, 3);
        assert!((v.regions[1].density - 0.01).abs() < 1.0e-5);
        assert_eq!(v.tiles[4 * 4 + 2][0], 3);
        assert_eq!(collect(&world, Vec3::Z * 500.0, &view()).regions[1].density, 0.0);
    }

    #[test]
    fn local_fog_needs_no_weather_and_skips_views_outside_its_bounds() {
        let mut world = RenderWorld3D::default();
        world.environment.fog_density = 0.0;
        assert!(!needed(&world));
        world.fog_volumes.push(FogVolume3D {
            position: Vec3::new(0.0, 0.0, -10.0), density: 0.1, ..Default::default()
        });
        assert!(needed(&world));
        assert!(!collect(&world, Vec3::ZERO, &view()).empty(&world));
        assert!(collect(&world, -Vec3::Z * 100.0, &view()).empty(&world));
    }

    #[test]
    fn a_nearer_volume_replaces_the_old_tile_bits() {
        let mut world = RenderWorld3D::default();
        let eye = Vec3::new(40000.0, 100.0, 32.0);
        let distant = FogVolume3D { position: eye + Vec3::new(50.0, 0.0, -100.0), density: 0.01, ..Default::default() };
        world.fog_volumes.resize(LIMIT, distant);
        world.fog_volumes.push(FogVolume3D { position: eye + Vec3::new(-5.0, 0.0, -10.0), ..distant });
        let v = collect(&world, eye, &view());
        assert_eq!(v.regions[0].centre, [-5.0, 0.0, -10.0]);
        assert_eq!(v.tiles[4 * 4 + 1][0], 1);
        assert_eq!(v.tiles[4 * 4 + 3][0], !1u32);
        assert_eq!(size_of::<super::super::GpuFogView>(), 2736);
    }
}
